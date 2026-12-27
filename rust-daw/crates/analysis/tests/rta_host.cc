// SPDX-License-Identifier: GPL-3.0-or-later
// Included by rta_host.rs. Two copies of the real owner-side code, the
// existing PBD ring implementation and real DSP on identical synthetic PCM.
// Only the session, port registration, process lock and route list are fake.
#include <algorithm>
#include <cassert>
#include <cmath>
#include <cstring>
#include <iostream>
#include <limits>
#include <memory>
#include <mutex>
#include <string>
#include <vector>
#include <fftw3.h>
#include <nlohmann/json.hpp>
#include "pbd/ringbuffer.h"

using Json = nlohmann::json;
namespace ARDOUR { std::mutex fft_planner_lock; }
namespace PBD { struct Mutex { using Lock = std::lock_guard<std::mutex>; }; }
#define LIBARDOUR_API
namespace DSP {
/*BASE*/
/*RTA*/
/*FILTER*/
}
#undef LIBARDOUR_API

void require (bool ok, char const* code) {
    if (!ok) throw std::string (code);
}

struct Delivery {
    using RTARingBuffer = PBD::RingBuffer<float>;
    using RTABufferList = std::vector<std::shared_ptr<RTARingBuffer>>;
    using RTABufferListPtr = std::shared_ptr<RTABufferList>;
    unsigned channels = 2;
    bool active = false;
    RTABufferListPtr rings;
    Delivery const& input_streams () const { return *this; }
    unsigned n_audio () const { return channels; }
    bool analysis_active () const { return active; }
    void set_analysis_active (bool next) { active = next; }
    void set_analysis_buffers (RTABufferListPtr next) { rings = std::move (next); }
};

struct Route {
    std::string name;
    std::shared_ptr<Delivery> port = std::make_shared<Delivery> ();
    bool is_monitor () const { return false; }
    bool is_auditioner () const { return false; }
    bool is_master () const { return name == "0"; }
    Route const& id () const { return *this; }
    std::string to_s () const { return name; }
    std::shared_ptr<Delivery> main_outs () const { return port; }
};
using Strip = std::shared_ptr<Route>;

struct Session {
    unsigned rate = 48000;
    std::vector<Strip> routes;
    std::mutex lock;
    unsigned sample_rate () const { return rate; }
    Session& engine () { return *this; }
    std::mutex& process_lock () { return lock; }
    auto get_routes () { return &routes; }
};

struct Fixture {
    Session session;
    Delivery::RTABufferListPtr buffers;
    std::vector<float> legacy;

    Fixture () {
        for (unsigned i = 0; i < 8; ++i) {
            auto route = std::make_shared<Route> ();
            route->name = std::to_string (i);
            session.routes.push_back (route);
        }
        buffers = std::make_shared<Delivery::RTABufferList> ();
        for (unsigned c = 0; c < 2; ++c) {
            buffers->push_back (std::make_shared<Delivery::RTARingBuffer> (session.rate));
        }
        auto master = session.routes[0]->port;
        master->rings = buffers;
        master->active = true;
    }

    auto& rings (size_t route) { return *session.routes.at (route)->port->rings; }

    void feed (size_t route, size_t count, size_t start, bool corrupt = false) {
        auto& channels = rings (route);
        for (size_t c = 0; c < channels.size (); ++c) {
            std::vector<float> pcm;
            double freq = route == 0 ? 1000. : 250. * route;
            for (size_t i = 0; i < count; ++i) {
                double t = (i + start) * 2. * M_PI / session.rate;
                pcm.push_back ((c == 0 ? 0.25 : -0.25) * std::sin (freq * t));
            }
            if (corrupt && c == 1) pcm.back () = std::numeric_limits<float>::quiet_NaN ();
            assert (channels[c]->write (pcm.data (), count) == count);
        }
    }
};

struct Native : Fixture {
#include "rta.inc.h"
};

#define RADOUR_RUST_ANALYSIS
#include "rta_meter.h"
struct Bridged : Fixture {
#include "rta.inc.h"
};

Json config (unsigned speed, unsigned warp, unsigned token, unsigned n = 2) {
    Json ids = Json::array ();
    for (unsigned i = 0; i < n; ++i) ids.push_back (std::to_string (i));
    return {{"routes", ids}, {"speed", speed}, {"warp", warp}, {"token", token}};
}

template<class Host> Json poll (Host& host) {
    host.legacy.clear ();
    auto legacy = [&] (float* pcm) {
        host.legacy.insert (host.legacy.end (), pcm, pcm + 2048);
    };
    host.consume_rta (legacy);
    auto frame = host.rta_frame ();
    assert (host.rta_frame ().is_null ());
    return frame;
}

struct Error {
    unsigned bins = 0;
    unsigned rows = 0;
    int max_diff = 0;
    double max_small = 0;
    double max_hz = 0;

    void compare (Json const& a, Json const& b, unsigned count, unsigned token) {
        assert (a.size () == 3 && b.size () == 3);
        assert (a.at ("token") == token && b.at ("token") == token);
        auto const& hz = a.at ("hz");
        assert (!hz.empty () && hz.size () <= 512 && hz.size () == b.at ("hz").size ());
        assert (a.at ("tenths").size () == count && b.at ("tenths").size () == count);
        for (size_t i = 0; i < hz.size (); ++i) {
            double diff = hz[i].get<double> () - b.at ("hz")[i].get<double> ();
            max_hz = std::max (max_hz, std::abs (diff));
        }
        for (unsigned id = 0; id < count; ++id) {
            ++rows;
            auto const key = std::to_string (id);
            auto const& x = a.at ("tenths").at (key);
            auto const& y = b.at ("tenths").at (key);
            assert (x.size () == hz.size () && y.size () == hz.size ());
            for (size_t i = 0; i < hz.size (); ++i) {
                ++bins;
                int p = x[i].get<int> ();
                int q = y[i].get<int> ();
                if (std::max (p, q) >= -1000) {
                    max_diff = std::max (max_diff, std::abs (p - q));
                } else {
                    double diff = std::pow (10., p / 200.) - std::pow (10., q / 200.);
                    max_small = std::max (max_small, std::abs (diff));
                }
            }
        }
    }
};

void common_stream () {
    Native native;
    Bridged bridge;
    Error error;
    unsigned token = 0;
    for (unsigned speed = 0; speed < 5; ++speed) {
        for (unsigned warp = 0; warp < 3; ++warp) {
            ++token;
            unsigned count = token == 15 ? 8 : 2;
            auto request = config (speed, warp, token, count);
            // Discard earlier shared-master samples at registration.
            native.feed (0, 7, 0);
            bridge.feed (0, 7, 0);
            assert (native.observe_rta (request) == true);
            assert (bridge.observe_rta (request) == true);
            size_t start = 0;
            for (unsigned n : {2047u, 1u, 5u * 2048u + 17u, 2048u}) {
                for (unsigned route = 0; route < count; ++route) {
                    native.feed (route, n, start);
                    bridge.feed (route, n, start);
                }
                start += n;
                auto a = poll (native);
                auto b = poll (bridge);
                assert (native.legacy == bridge.legacy);
                if (n == 2047) {
                    assert (a.is_null () && b.is_null () && bridge.legacy.empty ());
                } else {
                    assert (bridge.legacy.size () == 4096);
                    for (unsigned route = 0; route < count; ++route) {
                        for (auto& ring : bridge.rings (route)) assert (ring->read_space () == 0);
                    }
                    error.compare (a, b, count, token);
                }
            }
        }
    }
    std::cout << "Owner rows " << error.rows << " bins " << error.bins
              << " max Hz " << error.max_hz << " max tenths " << error.max_diff
              << " max quiet amplitude " << error.max_small << std::endl;
    assert (error.rows == 108 && error.max_hz <= .002 && error.max_diff <= 2 && error.max_small < 5e-7);
    assert (native.observe_rta (nullptr) == true);
    assert (bridge.observe_rta (nullptr) == true);
    assert (bridge.session.routes[0]->port->active);
    for (size_t i = 1; i < 8; ++i) {
        auto port = bridge.session.routes[i]->port;
        assert (!port->active && !port->rings);
    }
}

void rejected_steps_and_rollback () {
    Bridged h;
    assert (h.observe_rta (config (0, 1, 21)) == true);
    auto prior = h.session.routes[1]->port->rings;
    auto reject = [&] (Json request, std::string code) {
        try {
            h.observe_rta (request);
            assert (false);
        } catch (std::string const& error) {
            assert (error == code);
            assert (h.rta_token == 21 && h.session.routes[1]->port->rings == prior);
        }
    };
    reject (config (5, 1, 22), "rta_config");
    auto duplicate = config (0, 1, 23);
    duplicate["routes"].push_back ("1");
    reject (duplicate, "rta_route");
    h.session.routes[2]->port->channels = 13;
    reject (config (1, 0, 24, 3), "rta_budget");

    // Neither an untouched tap nor an invalid step is a measured silent row.
    h.feed (0, 2048, 0);
    auto only_first = poll (h);
    assert (only_first["tenths"].size () == 1 && only_first["tenths"].contains ("0"));
    h.feed (1, 2048, 0);
    auto first = poll (h);
    assert (first["tenths"].size () == 2);
    h.feed (1, 2048, 2048, true);
    auto valid = poll (h);
    assert (valid["tenths"].size () == 1 && valid["tenths"].contains ("0"));
    assert (h.rta[1].meter->bins () == 0);
    // Losing the last valid row clears old curves, even if no other tap
    // has fresh data. Neither continued damage nor starvation replays it.
    h.feed (0, 2048, 2048, true);
    auto blank = poll (h);
    assert (blank["token"] == 21 && blank["hz"] == first["hz"]);
    assert (blank["tenths"].is_object () && blank["tenths"].empty ());
    h.feed (0, 2048, 4096, true);
    assert (poll (h).is_null ());
    assert (poll (h).is_null ());
    h.feed (1, 2048, 0);
    auto clean = poll (h);
    assert (clean["tenths"].size () == 1);
    assert (first["tenths"]["1"] == clean["tenths"]["1"]);
    h.feed (0, 2048, 0);
    assert (poll (h) == first);
    assert (h.observe_rta (nullptr) == true);
    assert (poll (h).is_null ());
    assert (h.observe_rta (config (2, 0, 25, 1)) == true);
    h.feed (0, 2048, 0, true);
    assert (poll (h).is_null ());
    h.feed (0, 2048, 0);
    assert (poll (h)["token"] == 25);
    assert (h.observe_rta (nullptr) == true);
}

int main () {
    common_stream ();
    rejected_steps_and_rollback ();
}
