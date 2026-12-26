// SPDX-License-Identifier: GPL-3.0-or-later
// Included only in the temporary instrumented Win64 ClickProbe benchmark.
using Chunk = std::array<unsigned char, 12>;

Chunk save_chunk(Instance &instance) {
    auto *fx = instance.fx;
    void *location = nullptr;
    Chunk bytes;
    const auto length = fx->dispatcher(fx, 23, 0, 0, &location, 0);
    check(length == intptr_t(bytes.size()) && location, "unexpected ClickProbe state size");
    std::memcpy(bytes.data(), location, bytes.size());
    return bytes;
}

void load_chunk(Instance &instance, Chunk &bytes) {
    auto *fx = instance.fx;
    fx->dispatcher(fx, 24, 0, bytes.size(), bytes.data(), 0);
    check(save_chunk(instance) == bytes, "VST2 chunk mismatch");
}

class Editors {
    Chain &chain;
    Display *display = nullptr;
    Window root = 0;
    std::array<Window, 4> parents{};
    static int x(int i) { return 65 + i % 2 * 580; }
    static int y(int i) { return 55 + i / 2 * 320; }

    bool visible() {
        for (int i = 0; i < 4; ++i) {
            XImage *image = XGetImage(display, root, x(i), y(i), 360, 216, AllPlanes, ZPixmap);
            check(image != nullptr, "cannot read private Xvfb");
            const bool ok = XGetPixel(image, 8, 8) == 0xff00ff &&
                            XGetPixel(image, 352, 208) == 0x00ffff &&
                            XGetPixel(image, 51, 196) == 0x22dc92 &&
                            XGetPixel(image, 302, 196) == (i % 2 ? 0x22dc92 : 0x2c3441);
            XDestroyImage(image);
            if (!ok) return false;
        }
        return true;
    }

    void idle() {
        while (XPending(display)) {
            XEvent event;
            XNextEvent(display, &event);
        }
        for (auto &item : chain) item->call(effEditIdle);
        XFlush(display);
    }

public:
    bool open;
    explicit Editors(Chain &c) : chain(c), open(std::getenv("LAB_GUI_FOUR") != nullptr) {
        check(chain.size() == 4, "four instances required");
        if (!open) return;
        display = XOpenDisplay(":3");
        check(display && DisplayWidth(display, 0) == 1280 && DisplayHeight(display, 0) == 720,
              "private display missing");
        root = DefaultRootWindow(display);
        for (int i = 0; i < 4; ++i) {
            const Window w = XCreateSimpleWindow(display, root, x(i), y(i), 360, 216, 0, 0, 0);
            XMapRaised(display, w);
            XSync(display, False);
            auto *fx = chain[i]->fx;
            fx->dispatcher(fx, effEditOpen, 0, reinterpret_cast<intptr_t>(display),
                           reinterpret_cast<void *>(w), 0);
            parents[i] = w;
        }
        for (int attempt = 0; attempt < 120; ++attempt) {
            idle();
            std::this_thread::sleep_for(std::chrono::milliseconds(25));
            if (visible()) return;
        }
        check(false, "not all four Win32 editors painted their own gain");
    }

    void pump(std::future<void> &worker) {
        int ticks = 0;
        if (open) {
            auto next = std::chrono::steady_clock::now();
            do {
                idle();
                ++ticks;
                next += std::chrono::microseconds(33333);
            } while (worker.wait_until(next) == std::future_status::timeout);
        }
        worker.get();
        if (open) {
            check(visible(), "an editor disappeared during processing");
            for (int i = 0; i < 4; ++i) {
                chain[i]->call(effEditClose);
                XDestroyWindow(display, parents[i]);
            }
            XCloseDisplay(display);
        }
        std::cerr << "LAB_CLICK_GROUP visible=" << (open ? 4 : 0) << " ticks=" << ticks
                  << " chunks=4\n" << std::flush;
    }
};
