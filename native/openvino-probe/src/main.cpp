// Manual isolated diagnostic: no daemon, download, persistent cache configuration or AUTO.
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
#include <streambuf>
#include <string>
#include <vector>
#ifdef _WIN32
#include <cstdio>
#include <fcntl.h>
#include <io.h>
#endif

namespace {
constexpr std::size_t max_elements=4096, max_devices=32, trials=6;
using Clock=std::chrono::steady_clock;
void require(bool ok) {
    if (!ok) throw std::runtime_error("diagnostic rejected");
}
// A seekable bounded memory stream: several plugins patch metadata after
// serialization. Import reads the same bytes after all producer objects die.
constexpr std::size_t max_compiled_blob=64ULL*1024*1024;
class CompiledBlob final : public std::streambuf {
    std::vector<char> bytes_;
    std::size_t write_pos_{0};
    bool reading_{false};

    std::streamsize xsputn(const char* data,std::streamsize count) override {
        require(!reading_&&count>=0&&static_cast<std::uintmax_t>(count)<=max_compiled_blob-write_pos_);
        const auto n=static_cast<std::size_t>(count);
        if(n==0) return 0;
        const auto end=write_pos_+n;
        if(end>bytes_.capacity())
            bytes_.reserve(std::min(max_compiled_blob,std::max(end,bytes_.capacity()*2)));
        if(end>bytes_.size()) bytes_.resize(end);
        std::memcpy(bytes_.data()+write_pos_,data,n);
        write_pos_=end;
        return count;
    }
    int_type overflow(int_type value) override {
        if(traits_type::eq_int_type(value,traits_type::eof())) return traits_type::not_eof(value);
        const char byte=traits_type::to_char_type(value);
        xsputn(&byte,1);
        return value;
    }
    pos_type seekoff(off_type delta,std::ios_base::seekdir direction,std::ios_base::openmode mode) override {
        if(mode!=(reading_?std::ios_base::in:std::ios_base::out)) return pos_type(off_type(-1));
        const auto length=static_cast<off_type>(bytes_.size());
        off_type base{};
        if(direction==std::ios_base::cur)
            base=reading_?static_cast<off_type>(gptr()-eback()):static_cast<off_type>(write_pos_);
        else if(direction==std::ios_base::end) base=length;
        else if(direction!=std::ios_base::beg) return pos_type(off_type(-1));
        if(delta< -base||delta>length-base) return pos_type(off_type(-1));
        const auto next=base+delta;
        if(reading_) setg(bytes_.data(),bytes_.data()+next,bytes_.data()+bytes_.size());
        else write_pos_=static_cast<std::size_t>(next);
        return pos_type(next);
    }
    pos_type seekpos(pos_type pos,std::ios_base::openmode mode) override {
        return seekoff(static_cast<off_type>(pos),std::ios_base::beg,mode);
    }
public:
    std::size_t size() const { return bytes_.size(); }
    void write_blob(std::ostream& out) const {
        out.write(bytes_.data(),static_cast<std::streamsize>(bytes_.size()));
    }
    void read_blob(std::istream& in) {
        char buffer[8192];
        while(in) {
            in.read(buffer,sizeof(buffer));
            xsputn(buffer,in.gcount());
        }
        require(in.eof()&&!in.bad()&&!bytes_.empty());
    }
    void prepare_import() {
        require(!reading_&&!bytes_.empty());
        reading_=true;
        setg(bytes_.data(),bytes_.data(),bytes_.data()+bytes_.size());
    }
};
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
std::string bits(ov::Tensor tensor,const ov::Shape& expected) {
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
struct Shapes { ov::Shape input; ov::Shape output; };
Shapes reviewed_shapes(const std::shared_ptr<ov::Model>& model) {
    require(model->inputs().size()==1&&model->outputs().size()==1&&model->get_variables().empty());
    const auto input=model->input(), output=model->output();
    require(input.get_partial_shape().is_static()&&output.get_partial_shape().is_static());
    require(input.get_element_type()==ov::element::f32&&output.get_element_type()==ov::element::f32);
    Shapes shape{input.get_shape(),output.get_shape()};
    elements(shape.input);
    elements(shape.output);
    return shape;
}
void run_trials(ov::CompiledModel& compiled,std::ostream& out,const std::string& device,
                const Shapes& shape,const char* kind,std::uint64_t read_ns,std::uint64_t build_ns) {
    effective(compiled,device);
    require(compiled.inputs().size()==1&&compiled.outputs().size()==1);
    require(compiled.input().get_element_type()==ov::element::f32
        &&compiled.output().get_element_type()==ov::element::f32);
    require(compiled.input().get_shape()==shape.input&&compiled.output().get_shape()==shape.output);
    auto request=compiled.create_infer_request();
    ov::Tensor tensor(ov::element::f32,shape.input);
    auto* data=tensor.data<float>();
    const auto count=elements(shape.input);
    // Public deterministic synthetic input v1, identical across devices.
    for(std::size_t i=0;i<count;++i) data[i]=static_cast<float>(static_cast<int>(i%17)-8)/8.0f;
    request.set_input_tensor(tensor);
    header(out,kind);
    out<<"S\t"<<device<<'\t'<<shape_text(shape.input)<<'\t'<<shape_text(shape.output)
       <<'\t'<<read_ns<<'\t'<<build_ns<<'\n';
    for(std::size_t i=0;i<trials;++i) {
        effective(compiled,device);
        const auto start=Clock::now();
        request.infer();
        const auto infer_ns=elapsed(start);
        effective(compiled,device);
        out<<"T\t"<<i<<'\t'<<infer_ns<<'\t'<<bits(request.get_output_tensor(),shape.output)<<'\n';
    }
    out<<"END\t"<<trials<<'\n';
}
// OVA1: reviewed static two-input auxiliary IR, no implicit reshape or pooling.
std::uint32_t read_word(std::istream& in) {
    unsigned char bytes[4]{};
    in.read(reinterpret_cast<char*>(bytes),4);
    require(in.gcount()==4);
    return (static_cast<std::uint32_t>(bytes[0])<<24)
        |(static_cast<std::uint32_t>(bytes[1])<<16)
        |(static_cast<std::uint32_t>(bytes[2])<<8)
        |static_cast<std::uint32_t>(bytes[3]);
}
struct AuxBatch {
    ov::Shape input;
    ov::Shape output;
    std::vector<std::int64_t> ids;
    std::vector<std::int64_t> mask;
};
AuxBatch read_aux(std::istream& in,bool complete=true) {
    char magic[4]{};
    in.read(magic,4);
    require(in.gcount()==4&&std::string(magic,4)=="OVA1");
    const auto rows=read_word(in), columns=read_word(in), width=read_word(in);
    require(rows>0&&rows<=64&&columns>0&&columns<=4096&&width>0&&width<=4096);
    AuxBatch batch{ov::Shape{rows,columns},ov::Shape{rows,width},{},{}};
    const auto count=elements(batch.input);
    elements(batch.output);
    batch.ids.reserve(count);
    batch.mask.reserve(count);
    for(std::size_t i=0;i<count;++i) batch.ids.push_back(read_word(in));
    for(std::size_t row=0;row<rows;++row) {
        bool padding=false;
        for(std::size_t col=0;col<columns;++col) {
            const auto mask=in.get();
            require((mask==0||mask==1)&&!(padding&&mask==1)&&!(col==0&&mask==0));
            padding=mask==0;
            batch.mask.push_back(mask);
        }
    }
    if(complete) require(in.peek()==std::char_traits<char>::eof()&&in.eof()&&!in.bad());
    return batch;
}
template<class Inputs,class Outputs>
void check_aux_ports(const Inputs& inputs,const Outputs& outputs,const AuxBatch& batch) {
    require(inputs.size()==2&&outputs.size()==1);
    bool ids=false,mask=false;
    for(const auto& input:inputs) {
        const auto names=input.get_names();
        const bool is_ids=names.count("input_ids")==1;
        const bool is_mask=names.count("attention_mask")==1;
        require(is_ids!=is_mask&&input.get_partial_shape().is_static()
            &&input.get_shape()==batch.input&&input.get_element_type()==ov::element::i64);
        if(is_ids) { require(!ids); ids=true; }
        if(is_mask) { require(!mask); mask=true; }
    }
    require(ids&&mask&&outputs.front().get_partial_shape().is_static()
        &&outputs.front().get_shape()==batch.output
        &&outputs.front().get_element_type()==ov::element::f32);
}
void run_auxiliary(ov::CompiledModel& compiled,std::ostream& out,const std::string& device,
                   const AuxBatch& batch,std::uint64_t read_ns,std::uint64_t compile_ns) {
    effective(compiled,device);
    check_aux_ports(compiled.inputs(),compiled.outputs(),batch);
    auto request=compiled.create_infer_request();
    ov::Tensor ids(ov::element::i64,batch.input);
    ov::Tensor mask(ov::element::i64,batch.input);
    std::copy(batch.ids.begin(),batch.ids.end(),ids.data<std::int64_t>());
    std::copy(batch.mask.begin(),batch.mask.end(),mask.data<std::int64_t>());
    request.set_tensor("input_ids",ids);
    request.set_tensor("attention_mask",mask);
    effective(compiled,device);
    const auto inferring=Clock::now();
    request.infer();
    const auto infer_ns=elapsed(inferring);
    effective(compiled,device);
    const auto version=ov::get_openvino_version();
    require(version.buildNumber!=nullptr);
    out<<"OVA1\t"<<hex_text(version.buildNumber)<<'\t'<<device<<'\t'
       <<batch.output[0]<<'\t'<<batch.output[1]<<'\t'
       <<read_ns<<'\t'<<compile_ns<<'\t'<<infer_ns<<'\n'
       <<bits(request.get_output_tensor(),batch.output)<<"\nEND\n";
}
void auxiliary(std::ostream& out,const std::string& device,
               const std::string& xml,const std::string& bin,CompiledBlob* blob=nullptr) {
    const auto batch=read_aux(std::cin);
    ov::Core core;
    require(device_id(device)&&available(core).count(device)==1);
    const auto reading=Clock::now();
    const auto model=core.read_model(xml,bin);
    const auto read_ns=elapsed(reading);
    require(model->get_variables().empty());
    check_aux_ports(model->inputs(),model->outputs(),batch);
    const auto compiling=Clock::now();
    auto compiled=core.compile_model(model,device);
    const auto compile_ns=elapsed(compiling);
    run_auxiliary(compiled,out,device,batch,read_ns,compile_ns);
    if(blob) {
        std::ostream stream(blob);
        compiled.export_model(stream);
        stream.flush();
        require(stream.good()&&blob->size()>0);
    }
}
void auxiliary_import(std::ostream& out,const std::string& device) {
    const auto batch=read_aux(std::cin,false);
    const auto reading=Clock::now();
    CompiledBlob blob;
    blob.read_blob(std::cin);
    blob.prepare_import();
    std::istream stream(&blob);
    const auto read_ns=elapsed(reading);
    ov::Core core;
    require(device_id(device)&&available(core).count(device)==1);
    const auto importing=Clock::now();
    auto compiled=core.import_model(stream,device);
    const auto import_ns=elapsed(importing);
    require(!stream.bad()&&(!stream.fail()||stream.eof()));
    run_auxiliary(compiled,out,device,batch,read_ns,import_ns);
}
void run(ov::Core& core,std::ostream& out,const std::string& device,
         const std::string& xml,const std::string& bin) {
    require(device_id(device)&&available(core).count(device)==1);
    const auto start=Clock::now();
    const auto model=xml.empty()?graph():core.read_model(xml,bin);
    const auto read_ns=elapsed(start);
    const auto shape=reviewed_shapes(model);
    const auto compiling=Clock::now();
    auto compiled=core.compile_model(model,device);
    const auto compile_ns=elapsed(compiling);
    run_trials(compiled,out,device,shape,xml.empty()?"graph":"ir",read_ns,compile_ns);
}
std::uint64_t compile_export(std::ostream& fresh,CompiledBlob& blob,const std::string& device,
                             const std::string& xml,const std::string& bin) {
    ov::Core core;
    require(device_id(device)&&available(core).count(device)==1);
    const auto reading=Clock::now();
    const auto model=core.read_model(xml,bin);
    const auto read_ns=elapsed(reading);
    const auto shape=reviewed_shapes(model);
    const auto compiling=Clock::now();
    auto compiled=core.compile_model(model,device);
    const auto compile_ns=elapsed(compiling);
    run_trials(compiled,fresh,device,shape,"ir",read_ns,compile_ns);

    std::ostream stream(&blob);
    const auto exporting=Clock::now();
    compiled.export_model(stream);
    stream.flush();
    const auto export_ns=elapsed(exporting);
    require(stream.good()&&blob.size()>0);
    return export_ns;
}
void import_run(std::ostream& out,CompiledBlob& blob,const std::string& device) {
    ov::Core core;
    require(device_id(device)&&available(core).count(device)==1);
    const auto preparing=Clock::now();
    blob.prepare_import();
    std::istream stream(&blob);
    const auto prepare_ns=elapsed(preparing);
    const auto loading=Clock::now();
    auto compiled=core.import_model(stream,device);
    const auto import_ns=elapsed(loading);
    require(!stream.bad()&&(!stream.fail()||stream.eof()));
    require(compiled.inputs().size()==1&&compiled.outputs().size()==1);
    require(compiled.input().get_partial_shape().is_static()
        &&compiled.output().get_partial_shape().is_static());
    const Shapes shape{compiled.input().get_shape(),compiled.output().get_shape()};
    run_trials(compiled,out,device,shape,"ir",prepare_ns,import_ns);
}
void roundtrip(std::ostream& out,const std::string& device,const std::string& xml,const std::string& bin) {
    CompiledBlob blob;
    std::ostringstream fresh, imported;
    fresh.imbue(std::locale::classic());
    imported.imbue(std::locale::classic());
    const auto export_ns=compile_export(fresh,blob,device,xml,bin);
    import_run(imported,blob,device);
    // A native import call, not a persistent cache hit.
    out<<"OVR1\t"<<blob.size()<<'\t'<<export_ns<<'\n'<<fresh.str()<<imported.str();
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
        } else if(argc==5&&(std::string(argv[1])=="aux-ir"||std::string(argv[1])=="aux-ir-export")) {
#ifdef _WIN32
            require(_setmode(_fileno(stdin),_O_BINARY)!=-1);
#endif
            const auto xml=reviewed_path(argv[3],".xml",64ULL*1024*1024);
            const auto bin=reviewed_path(argv[4],".bin",4ULL*1024*1024*1024);
            if(std::string(argv[1])=="aux-ir-export") {
                CompiledBlob blob;
                auxiliary(out,argv[2],xml,bin,&blob);
                const auto capture=out.str();
#ifdef _WIN32
                require(_setmode(_fileno(stdout),_O_BINARY)!=-1);
#endif
                std::cout.imbue(std::locale::classic());
                std::cout<<"OAX1\t"<<capture.size()<<'\t'<<blob.size()<<'\n'<<capture;
                blob.write_blob(std::cout);
                return std::cout.good()?0:1;
            }
            auxiliary(out,argv[2],xml,bin);
        } else if(argc==3&&std::string(argv[1])=="aux-ir-import") {
#ifdef _WIN32
            require(_setmode(_fileno(stdin),_O_BINARY)!=-1);
#endif
            auxiliary_import(out,argv[2]);
        } else if(argc==5&&(std::string(argv[1])=="ir"||std::string(argv[1])=="ir-roundtrip"
                              ||std::string(argv[1])=="ir-cache-export")) {
            const auto xml=reviewed_path(argv[3],".xml",64ULL*1024*1024);
            const auto bin=reviewed_path(argv[4],".bin",4ULL*1024*1024*1024);
            if(std::string(argv[1])=="ir-cache-export") {
                CompiledBlob blob;
                compile_export(out,blob,argv[2],xml,bin);
                const auto capture=out.str();
#ifdef _WIN32
                require(_setmode(_fileno(stdout),_O_BINARY)!=-1);
#endif
                std::cout.imbue(std::locale::classic());
                std::cout<<"OVX1\t"<<capture.size()<<'\t'<<blob.size()<<'\n'<<capture;
                blob.write_blob(std::cout);
                return std::cout.good()?0:1;
            }
            if(std::string(argv[1])=="ir-roundtrip") roundtrip(out,argv[2],xml,bin);
            else {
                ov::Core core;
                run(core,out,argv[2],xml,bin);
            }
        } else if(argc==3&&std::string(argv[1])=="ir-cache-import") {
            // Internal mode: the Rust runner has already verified the reviewed
            // receipt and artifact bytes. Never use raw vendor blobs here.
#ifdef _WIN32
            require(_setmode(_fileno(stdin),_O_BINARY)!=-1);
#endif
            CompiledBlob blob;
            blob.read_blob(std::cin);
            import_run(out,blob,argv[2]);
        } else {
            std::cerr<<"usage: rust-ai-ov-probe inventory | graph DEVICE | ir DEVICE XML BIN | ir-roundtrip DEVICE XML BIN\n";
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
