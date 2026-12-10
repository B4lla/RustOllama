// Direct single-backend graph, not llama generation or a scheduler.
#include "ggml.h"
#include "ggml-backend.h"
#include "ggml-alloc.h"
#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <iomanip>
#include <iostream>
#include <limits>
#include <memory>
#include <set>
#include <sstream>
#include <stdexcept>
#include <string>
#include <type_traits>
#include <vector>

namespace {
constexpr int K=64, M=8, N=4, trials=6;
constexpr std::size_t max_devices=32;
using clock_type=std::chrono::steady_clock;
void require(bool ok){if(!ok)throw std::runtime_error("probe rejected");}
std::uint64_t ns(clock_type::time_point t){
    auto n=std::chrono::duration_cast<std::chrono::nanoseconds>(clock_type::now()-t).count();
    require(n>=0);return static_cast<std::uint64_t>(n);
}
std::string checked(const char* p,std::size_t limit,bool optional=false){
    if(!p){require(optional);return {};}
    std::size_t n=0;
    while(n<=limit&&p[n]!='\0')++n;
    require(n<=limit&&(optional||n!=0));
    return std::string(p,n);
}
std::string hex(const std::string& value){
    if(value.empty())return "-";
    constexpr char digits[]="0123456789abcdef";
    std::string out;out.reserve(value.size()*2);
    for(unsigned char c:value){out+=digits[c>>4];out+=digits[c&15];}
    return out;
}
bool token(const std::string& s){
    return !s.empty()&&s.size()<=128&&std::all_of(s.begin(),s.end(),[](unsigned char c){
        return (c>='a'&&c<='z')||(c>='A'&&c<='Z')||(c>='0'&&c<='9')||c=='.'||c=='_'||c==':'||c=='-';
    });
}
struct Device{
    ggml_backend_dev_t dev;
    std::string backend,type,name,description,id;
    std::uint64_t total,free;
};
std::vector<Device> devices(){
    std::vector<Device> out;
    std::set<std::pair<std::string,std::string>> names;
    // Static upstream registration, no dynamic plugin discovery/load.
    const auto count=ggml_backend_dev_count();
    require(count>0&&count<=max_devices);
    for(std::size_t i=0;i<count;++i){
        auto dev=ggml_backend_dev_get(i);require(dev!=nullptr);
        auto reg=ggml_backend_dev_backend_reg(dev);require(reg!=nullptr);
        auto regname=checked(ggml_backend_reg_name(reg),128);
        std::string backend;
        if(regname=="CPU")backend="CPU";
        else if(regname=="Vulkan"||regname=="VULKAN")backend="VULKAN";
        else if(regname=="SYCL")backend="SYCL";
        else continue; // never choose another backend or assume Intel by name
        if(backend!="CPU"&&backend!=RUST_AI_VARIANT)continue;
        ggml_backend_dev_props props{};
        ggml_backend_dev_get_props(dev,&props);
        std::string type;
        if(props.type==GGML_BACKEND_DEVICE_TYPE_CPU&&backend=="CPU")type="CPU";
        else if(props.type==GGML_BACKEND_DEVICE_TYPE_GPU&&backend!="CPU")type="GPU";
        else if(props.type==GGML_BACKEND_DEVICE_TYPE_IGPU&&backend!="CPU")type="IGPU";
        else continue;
        auto name=checked(props.name,128);
        auto desc=checked(props.description,512,true);
        auto id=checked(props.device_id,128,true);
        require(token(name)&&(id.empty()||token(id)));
        require(names.emplace(backend,name).second);
        const auto total=static_cast<std::uint64_t>(props.memory_total);
        const auto free=static_cast<std::uint64_t>(props.memory_free);
        require(free<=total);
        out.push_back({dev,backend,type,name,desc,id,total,free});
    }
    require(!out.empty());return out;
}
void record(std::ostream& out,const Device& d){
    out<<"D\t"<<d.backend<<'\t'<<d.type<<'\t'<<hex(d.name)<<'\t'<<hex(d.description)<<'\t'<<hex(d.id)<<'\t';
    if(d.total==0)out<<"-\t-";
    else out<<d.total<<'\t'<<d.free;
    out<<'\n';
}
Device exact(const std::vector<Device>& all,const std::string& backend,const std::string& name,const std::string& id){
    require(token(name)&&(id=="-"||token(id)));
    if(backend!="CPU")require(id!="-");
    const auto it=std::find_if(all.begin(),all.end(),[&](const Device& d){
        return d.backend==backend&&d.name==name&&(d.id.empty()?"-":d.id)==id;
    });
    require(it!=all.end());return *it;
}
bool exact_buffer_type(ggml_backend_buffer_type_t buffer_type,const Device& selected){
    if(!buffer_type)return false;
    const auto owner=ggml_backend_buft_get_device(buffer_type);
    if(owner==selected.dev)return true;
    // The pinned GGML exposes its canonical CPU host buffer with no owner.
    // Accept only this exact buffer type for a verified CPU backend; do not
    // use a host buffer as evidence of allocation on an accelerator.
    return selected.backend=="CPU"&&owner==nullptr&&
        buffer_type==ggml_backend_cpu_buffer_type()&&ggml_backend_buft_is_host(buffer_type);
}
template<class T,void(*Free)(T)>
using owner=std::unique_ptr<std::remove_pointer_t<T>,decltype(Free)>;
std::string graph(const Device& selected){
    static_assert(sizeof(float)==sizeof(std::uint32_t));
    static_assert(std::numeric_limits<float>::is_iec559);
    std::ostringstream result;
    result<<"AGP1\t"<<RUST_AI_COMMIT<<'\t'<<RUST_AI_VARIANT<<"\tGRAPH\n";
    record(result,selected);
    {
        const auto started=clock_type::now();
        owner<ggml_backend_t,ggml_backend_free> backend(ggml_backend_dev_init(selected.dev,nullptr),ggml_backend_free);
        require(backend&&ggml_backend_get_device(backend.get())==selected.dev);
        const auto buft=ggml_backend_get_default_buffer_type(backend.get());
        require(exact_buffer_type(buft,selected));
        ggml_init_params params{};
        params.mem_size=ggml_tensor_overhead()*3+ggml_graph_overhead_custom(16,false)+4096;
        params.no_alloc=true;
        owner<ggml_context*,ggml_free> ctx(ggml_init(params),ggml_free);
        require(ctx!=nullptr);
        auto* a=ggml_new_tensor_2d(ctx.get(),GGML_TYPE_F32,K,M);
        auto* b=ggml_new_tensor_2d(ctx.get(),GGML_TYPE_F32,K,N);
        require(a&&b);
        auto* c=ggml_mul_mat(ctx.get(),a,b);require(c);
        auto* gf=ggml_new_graph_custom(ctx.get(),16,false);require(gf);
        ggml_build_forward_expand(gf,c);
        require(ggml_backend_dev_supports_op(selected.dev,c));
        owner<ggml_backend_buffer_t,ggml_backend_buffer_free> buffer(
            ggml_backend_alloc_ctx_tensors(ctx.get(),backend.get()),ggml_backend_buffer_free);
        require(buffer&&ggml_backend_buffer_get_type(buffer.get())==buft);
        require(a->buffer==buffer.get()&&b->buffer==buffer.get()&&c->buffer==buffer.get());
        const auto bytes=ggml_backend_buffer_get_size(buffer.get());require(bytes>0);
        result<<"G\t"<<ns(started)<<'\t'<<bytes<<'\n';
        std::array<float,K*M> av{};
        std::array<float,K*N> bv{};
        std::array<float,M*N> cv{};
        for(int t=0;t<trials;++t){
            for(int m=0;m<M;++m)for(int k=0;k<K;++k)av[m*K+k]=static_cast<float>((m*3+k+t)%11-5);
            for(int n=0;n<N;++n)for(int k=0;k<K;++k)bv[n*K+k]=static_cast<float>((n*7+k*2+t*3)%13-6);
            auto begin=clock_type::now();
            ggml_backend_tensor_set(a,av.data(),0,sizeof(av));
            ggml_backend_tensor_set(b,bv.data(),0,sizeof(bv));
            ggml_backend_synchronize(backend.get());
            const auto upload=ns(begin);
            begin=clock_type::now();
            require(ggml_backend_graph_compute(backend.get(),gf)==GGML_STATUS_SUCCESS);
            ggml_backend_synchronize(backend.get());
            const auto compute=ns(begin);
            begin=clock_type::now();
            ggml_backend_tensor_get(c,cv.data(),0,sizeof(cv));
            ggml_backend_synchronize(backend.get());
            const auto download=ns(begin);
            require(ggml_backend_get_device(backend.get())==selected.dev&&
                exact_buffer_type(ggml_backend_buffer_get_type(buffer.get()),selected));
            result<<"T\t"<<t<<'\t'<<upload<<'\t'<<compute<<'\t'<<download;
            for(float value:cv){
                require(std::isfinite(value));
                std::uint32_t bits=0;std::memcpy(&bits,&value,sizeof(bits));
                result<<'\t'<<std::hex<<std::setw(8)<<std::setfill('0')<<bits<<std::dec;
            }
            result<<'\n';
        }
        // No scheduler, other device, or fallback selected by this helper.
        // Backend internals/driver and physical execution remain to be verified.
    }
    result<<"END\n";return result.str();
}
}
int main(int argc,char** argv){
    try{
        const auto all=devices();
        if(argc==2&&std::string(argv[1])=="inventory"){
            std::ostringstream out;
            out<<"AGP1\t"<<RUST_AI_COMMIT<<'\t'<<RUST_AI_VARIANT<<"\tINVENTORY\n";
            for(const auto& d:all)record(out,d);
            out<<"END\n";std::cout<<out.str();
        }else if(argc==5&&std::string(argv[1])=="graph"){
            const std::string backend=argv[2];
            require(backend=="CPU"||backend==RUST_AI_VARIANT);
            std::cout<<graph(exact(all,backend,argv[3],argv[4]));
        }else{
            std::cerr<<"ggml-arc-probe inventory | graph CPU|VULKAN|SYCL DEVICE_NAME DEVICE_ID_OR_DASH\n";
            return 2;
        }
        return std::cout.good()?0:1;
    }catch(...){
        // No raw exception, path, device data or driver diagnostics leaked.
        std::cerr<<"ggml-arc-probe failed\n";return 1;
    }
}
