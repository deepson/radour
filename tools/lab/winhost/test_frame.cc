// SPDX-License-Identifier: GPL-3.0-or-later
#include <asio/local/connect_pair.hpp>
#include <asio/local/stream_protocol.hpp>
#include <cassert>
#include <cstring>
#include <thread>
#include <vector>
#include "src/common/communication/dawlab_frame.h"

int main() {
    using Socket=asio::local::stream_protocol::socket;
    asio::io_context ctx;
    Socket tx(ctx), rx(ctx);
    asio::local::connect_pair(tx,rx);
    const size_t lengths[]={0,1,16,dawlab::initial-1,dawlab::initial,
                            dawlab::initial+1,8192,1<<20,3,0};
    std::thread writer([&]() {
        for (auto size:lengths) {
            std::vector<uint8_t> v(size+7,255);
            for (size_t i=0;i<size;++i) v[i]=uint8_t(i*17);
            dawlab::send(tx,v,size);
        }
        // Split a frame into byte-sized writes, then corrupt its version.
        std::array<unsigned char,192> bytes{};
        dawlab::Header hdr{dawlab::magic,1};
        std::memcpy(bytes.data(),&hdr,sizeof(hdr));
        bytes[sizeof(hdr)]=43;
        for(auto& b:bytes) asio::write(tx,asio::buffer(&b,1));
        bytes[0]^=1;
        asio::write(tx,asio::buffer(bytes));
        tx.close();
    });
    std::vector<uint8_t> v;
    for (auto size:lengths) {
        auto actual=dawlab::receive(rx,v);
        assert(actual==size && v.size()==size);
        for (size_t i=0;i<size;++i) assert(v[i]==uint8_t(i*17));
    }
    assert(dawlab::receive(rx,v)==1 && v[0]==43);
    bool rejected=false;
    try { dawlab::receive(rx,v); } catch(const std::runtime_error&) { rejected=true; }
    assert(rejected);
    writer.join();
}
