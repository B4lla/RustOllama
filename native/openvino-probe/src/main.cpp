// Manual isolated diagnostic: no daemon, download, cache configuration or AUTO.
#include <openvino/openvino.hpp>
#include <openvino/opsets/opset8.hpp>
#include <openvino/runtime/properties.hpp>
#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <filesystem>
#include <iomanip>
#include <iostream>
#include <limits>
#include <locale>
#include <memory>
#include <set>
#include <sstream>
#include <stdexcept>
#include <string>
#include <vector>

namespace {
constexpr std::size_t max_elements=4096, max_devices=32, trials=6;
using Clock=std::chrono::steady_clock;
void require(bool ok) {
    if (!ok) throw std::runtime_error("diagnostic rejected");
}
bool device_id(const std::string& id) {
    for (const std::string prefix : {"CPU", "GPU", "NPU"}) {
        if (id==prefix) return true;
        if (id.size()>prefix.size()+1 && id.size()<=prefix.size()+6
            && id.compare(0,prefix.size()+1,prefix+".")==0
            && std::all_of(id.begin()+static_cast<std::ptrdiff_t>(prefix.size()+1),
                id.end(),[](char c){return c>='0'&&c<='9';})) return true;
    }
    return false;
}
std::string hex_text(const std::string& s) {
    require(!s.empty()&&s.size()<=512);
    constexpr char digits[]="0123456789abcdef";
    std::string out;
    for (unsigned char c:s) {
        out.push_back(digits[c>>4]);
        out.push_back(digits[c&15]);
    }
    return out;
}
std::set<std::string> available(ov::Core& core) {
    auto devices=core.get_available_devices();
    require(devices.size()<=max_devices);
    std::set<std::string> result;
    for(const auto& d:devices) if(device_id(d)) require(result.insert(d).second);
    return result;
}
void header(std::ostream& out,const char* kind) {
    const auto version=ov::get_openvino_version();
    require(version.buildNumber!=nullptr);
    out<<"OVP1\t"<<kind<<'\t'<<hex_text(version.buildNumber)<<'\n';
}
std::uint64_t elapsed(Clock::time_point start) {
    const auto ns=std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now()-start).count();
    require(ns>0);
    return static_cast<std::uint64_t>(ns);
}
std::size_t elements(const ov::Shape& shape) {
    require(!shape.empty()&&shape.size()<=8);
    std::size_t n=1;
    for(auto dim:shape) {
        require(dim!=0&&dim<=max_elements&&n<=max_elements/dim);
        n*=dim;
    }
    return n;
}
std::string shape_text(const ov::Shape& shape) {
    elements(shape);
    std::ostringstream s;
    s.imbue(std::locale::classic());
    for(std::size_t i=0;i<shape.size();++i) {
        if(i) s<<',';
        s<<shape[i];
    }
    return s.str();
}
std::shared_ptr<ov::Model> graph() {
    auto input=std::make_shared<ov::opset8::Parameter>(ov::element::f32,ov::Shape{1,16});
    auto relu=std::make_shared<ov::opset8::Relu>(input);
    return std::make_shared<ov::Model>(ov::OutputVector{relu->output(0)},ov::ParameterVector{input});
}
std::string reviewed_path(const char* raw,const char* ext,std::uintmax_t cap) {
    const std::string s(raw);
    // ASCII paths in a trusted directory only; not a sandbox or TOCTOU defense.
    require(!s.empty()&&s.size()<=4096&&std::all_of(s.begin(),s.end(),
        [](unsigned char c){return c>=32&&c<127;}));
    const std::filesystem::path p(s);
    require(p.is_absolute()&&p.extension()==ext&&std::filesystem::is_regular_file(p));
    require(std::filesystem::file_size(p)<=cap);
    return s;
}
void effective(ov::CompiledModel& model,const std::string& requested) {
    const auto devices=model.get_property(ov::execution_devices);
    // No ambiguous GPU/GPU.0 aliases or silent CPU fallback.
    require(devices.size()==1&&devices.front()==requested);
}
std::string bits(const ov::Tensor& tensor,const ov::Shape& expected) {
    require(tensor.get_element_type()==ov::element::f32&&tensor.get_shape()==expected);
    const auto n=elements(expected);
    require(tensor.get_size()==n);
    const auto* values=tensor.data<const float>();
    std::ostringstream out;
    out.imbue(std::locale::classic());
    out<<std::hex<<std::setfill('0');
    static_assert(sizeof(float)==sizeof(std::uint32_t)&&std::numeric_limits<float>::is_iec559);
    for(std::size_t i=0;i<n;++i) {
        require(std::isfinite(values[i]));
        std::uint32_t word{};
        std::memcpy(&word,&values[i],sizeof(word));
        out<<std::setw(8)<<word;
    }
    return out.str();
}
void inventory(ov::Core& core,std::ostream& out) {
    const auto devices=available(core);
    header(out,"inventory");
    for(const auto& id:devices) {
        std::string name="-";
        try { name=hex_text(core.get_property(id,ov::device::full_name)); }
        catch(const std::exception&) { name="-"; }
        out<<"D\t"<<id<<'\t'<<name<<'\n';
    }
    out<<"END\t"<<devices.size()<<'\n';
}
void run(ov::Core& core,std::ostream& out,const std::string& device,
         const std::string& xml,const std::string& bin) {
    require(device_id(device)&&available(core).count(device)==1);
    auto start=Clock::now();
    const auto model=xml.empty()?graph():core.read_model(xml,bin);
    const auto read_ns=elapsed(start);
    // Only one static f32 input and output and no variables.
    require(model->inputs().size()==1&&model->outputs().size()==1&&model->get_variables().empty());
    const auto input=model->input(), output=model->output();
    require(input.get_partial_shape().is_static()&&output.get_partial_shape().is_static());
    require(input.get_element_type()==ov::element::f32&&output.get_element_type()==ov::element::f32);
    const auto input_shape=input.get_shape(), output_shape=output.get_shape();
    const auto count=elements(input_shape);
    elements(output_shape);
    start=Clock::now();
    auto compiled=core.compile_model(model,device);
    const auto compile_ns=elapsed(start);
    effective(compiled,device);
    require(compiled.input().get_shape()==input_shape&&compiled.output().get_shape()==output_shape);
    auto request=compiled.create_infer_request();
    ov::Tensor tensor(ov::element::f32,input_shape);
    auto* data=tensor.data<float>();
    // Public deterministic synthetic input v1, identical across devices.
    for(std::size_t i=0;i<count;++i) data[i]=static_cast<float>(static_cast<int>(i%17)-8)/8.0f;
    request.set_input_tensor(tensor);
    header(out,xml.empty()?"graph":"ir");
    out<<"S\t"<<device<<'\t'<<shape_text(input_shape)<<'\t'<<shape_text(output_shape)
       <<'\t'<<read_ns<<'\t'<<compile_ns<<'\n';
    for(std::size_t i=0;i<trials;++i) {
        effective(compiled,device);
        start=Clock::now();
        request.infer();
        const auto infer_ns=elapsed(start);
        effective(compiled,device);
        out<<"T\t"<<i<<'\t'<<infer_ns<<'\t'<<bits(request.get_output_tensor(),output_shape)<<'\n';
    }
    out<<"END\t"<<trials<<'\n';
}
}
int main(int argc,char** argv) {
    try {
        std::ostringstream out;
        out.imbue(std::locale::classic());
        if(argc==2&&std::string(argv[1])=="inventory") {
            ov::Core core;
            inventory(core,out);
        } else if(argc==3&&std::string(argv[1])=="graph") {
            ov::Core core;
            run(core,out,argv[2],"","");
        } else if(argc==5&&std::string(argv[1])=="ir") {
            const auto xml=reviewed_path(argv[3],".xml",64ULL*1024*1024);
            const auto bin=reviewed_path(argv[4],".bin",4ULL*1024*1024*1024);
            ov::Core core;
            run(core,out,argv[2],xml,bin);
        } else {
            std::cerr<<"usage: rust-ai-ov-probe inventory | graph DEVICE | ir DEVICE XML BIN\n";
            return 2;
        }
        // Emit after runtime objects are destroyed; not proof of OS cleanup.
        std::cout<<out.str();
        return std::cout.good()?0:1;
    } catch(const std::exception&) {
        std::cerr<<"OpenVINO diagnostic failed or outside supported subset\n";
        return 1;
    }
}
