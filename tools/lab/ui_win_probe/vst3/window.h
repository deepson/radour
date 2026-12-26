// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from ../editor_win32.h. Keep the two fixtures pixel compatible.
static void fill(HDC dc, Box b, COLORREF color) {
    RECT area = {b.x0, b.y0, b.x1, b.y1};
    SetDCBrushColor(dc, color);
    FillRect(dc, &area, (HBRUSH)GetStockObject(DC_BRUSH));
}

static void label(HDC dc, Box b, const WCHAR *caption) {
    RECT r = {b.x0, b.y0, b.x1, b.y1};
    DrawTextW(dc, caption, -1, &r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
}

static void paint(View *s, HDC dc, int w, int h) {
    static const WCHAR *const labels[] = {L"25%", L"50%", L"75%", L"100%"};
    float v = float(s->owner->gain.load());
    fill(dc, (Box){0, 0, w, h}, RGB(18, 24, 34));
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, RGB(245, 249, 255));
    label(dc, scaled((Box){20, 2, 340, 32}, w, h), L"DAW LAB     /     CLICK PROBE 3");
    for (int i = 0; i < ACTIONS; ++i) {
        Box b = scaled(buttons[i], w, h);
        COLORREF color = i == RESIZE ? (s->refused ? RGB(175, 70, 40) : RGB(95, 65, 165))
                                    : (v == (i + 1) * 0.25f ? RGB(0, 116, 92) : RGB(50, 75, 110));
        fill(dc, b, i == s->mouse.pressed ? RGB(142, 90, 15) : color);
        label(dc, b, i != RESIZE ? labels[i] : !s->enlarged ? L"150%" : L"100%");
    }
    Box bar = scaled(meter, w, h);
    fill(dc, bar, RGB(44, 52, 65));
    bar.x1 = bar.x0 + (int)((bar.x1 - bar.x0) * v + 0.5f);
    fill(dc, bar, RGB(34, 220, 146));
    fill(dc, scaled(pulse, w, h), s->mouse.clicks & 1 ? RGB(255, 202, 48) : RGB(48, 110, 167));
    fill(dc, scaled(origin, w, h), RGB(255, 0, 255));
    fill(dc, scaled(corner, w, h), RGB(0, 255, 255));
    if (s->mouse.clicks) {
        int x = s->mouse.x, y = s->mouse.y;
        fill(dc, (Box){x - 2, y - 2, x + 3, y + 3}, RGB(255, 38, 78));
    }
}

LRESULT CALLBACK View::proc(HWND win, UINT msg, WPARAM wp, LPARAM lp) {
    View *s = (View *)GetWindowLongPtrW(win, GWLP_USERDATA);
    if (msg == WM_NCCREATE) {
        s = static_cast<View *>(((CREATESTRUCTW *)lp)->lpCreateParams);
        SetWindowLongPtrW(win, GWLP_USERDATA, (LONG_PTR)s);
        s->window = win;
    }
    if (!s) return DefWindowProcW(win, msg, wp, lp);
    RECT client;
    switch (msg) {
    case WM_KEYDOWN:
        if (wp == VK_SPACE || wp == 'A') {
            s->addRef();
            s->activate(wp == VK_SPACE ? UNITY : HALF);
            s->redraw();
            s->release();
            return 0;
        }
        break;
    case WM_ERASEBKGND: return 1;
    case WM_PAINT: {
        PAINTSTRUCT ps;
        HDC dc = BeginPaint(win, &ps);
        if (dc && GetClientRect(win, &client)) paint(s, dc, client.right, client.bottom);
        EndPaint(win, &ps);
        return 0;
    }
    case WM_LBUTTONDOWN:
    case WM_LBUTTONUP: {
        int x = (int16_t)LOWORD(lp), y = (int16_t)HIWORD(lp);
        if (!GetClientRect(win, &client)) return 0;
        if (msg == WM_LBUTTONDOWN) {
            SetFocus(win);
            s->mouse.pressed = hit(x, y, client.right, client.bottom);
            if (s->mouse.pressed != NONE) SetCapture(win);
        } else {
            int id = release_button(&s->mouse, x, y, client.right, client.bottom);
            if (GetCapture() == win) ReleaseCapture();
            if (id != NONE) {
                s->addRef();
                s->activate(id);
                s->redraw();
                s->release();
            }
            return 0;
        }
        if (s->window == win) InvalidateRect(win, NULL, FALSE);
        return 0;
    }
    case WM_SIZE:
        s->mouse.clicks = 0;
        /* fall through */
    case WM_CANCELMODE:
    case WM_CAPTURECHANGED:
        cancel(&s->mouse);
        if (msg == WM_CANCELMODE && GetCapture() == win) ReleaseCapture();
        InvalidateRect(win, NULL, FALSE);
        return 0;
    case WM_NCDESTROY:
        SetWindowLongPtrW(win, GWLP_USERDATA, 0);
        s->window = NULL;
        cancel(&s->mouse);
        break;
    }
    return DefWindowProcW(win, msg, wp, lp);
}

static HINSTANCE module() { return reinterpret_cast<HINSTANCE>(&__ImageBase); }

void View::redraw() {
    if (window) InvalidateRect(window, nullptr, FALSE);
}

void View::sizeWindow() {
    if (window) {
        SetWindowPos(window, nullptr, 0, 0, rect.right, rect.bottom,
                     SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
        redraw();
    }
}

tresult PLUGIN_API View::removed() {
    if (window && !DestroyWindow(window)) return kResultFalse;
    if (klass && !UnregisterClassW(MAKEINTATOM(klass), module())) return kResultFalse;
    klass = 0;
    return kResultOk;
}

tresult PLUGIN_API View::attached(void *parent, FIDString type) {
    if (isPlatformTypeSupported(type) != kResultTrue || !IsWindow((HWND)parent) ||
        window || removed() != kResultOk) return kResultFalse;
    WCHAR name[] = L"LabClick3_0000000000000000";
    uintptr_t key = reinterpret_cast<uintptr_t>(this);
    for (unsigned i = 0; i < 16; ++i, key >>= 4) name[10+i] = L"0123456789ABCDEF"[key & 15];
    WNDCLASSW cls = {};
    cls.hInstance = module();
    cls.lpszClassName = name;
    cls.lpfnWndProc = proc;
    cls.hCursor = LoadCursorW(nullptr, MAKEINTRESOURCEW(32512));
    klass = RegisterClassW(&cls);
    if (!klass) return kResultFalse;
    mouse = {NONE, 0, 0, 0};
    refused = false;
    if (!CreateWindowExW(0, MAKEINTATOM(klass), L"Lab Click Probe 3", WS_CHILD | WS_VISIBLE,
                         0, 0, rect.right, rect.bottom, (HWND)parent, nullptr, module(), this)) {
        removed();
        return kResultFalse;
    }
    return kResultOk;
}
