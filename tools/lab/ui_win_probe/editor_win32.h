/* SPDX-License-Identifier: GPL-3.0-or-later
 * Included only by probe.c. One child HWND per instance on the editor thread.
 * No global hooks, timers, event injection, path lookup or file access.
 */
extern IMAGE_DOS_HEADER __ImageBase;
#define MODULE ((HINSTANCE)&__ImageBase)

static void fill(HDC dc, Box b, COLORREF color) {
    RECT area = {b.x0, b.y0, b.x1, b.y1};
    SetDCBrushColor(dc, color);
    FillRect(dc, &area, (HBRUSH)GetStockObject(DC_BRUSH));
}

static void label(HDC dc, Box b, const WCHAR *caption) {
    RECT r = {b.x0, b.y0, b.x1, b.y1};
    DrawTextW(dc, caption, -1, &r, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
}

static void paint(Instance *s, HDC dc, int w, int h) {
    static const WCHAR *const labels[] = {L"25%", L"50%", L"75%", L"100%"};
    float v = get(&s->descriptor.effect, 0);
    s->painted = v;
    fill(dc, (Box){0, 0, w, h}, RGB(18, 24, 34));
    SetBkMode(dc, TRANSPARENT);
    SetTextColor(dc, RGB(245, 249, 255));
    label(dc, scaled((Box){20, 2, 340, 32}, w, h), L"DAW LAB     /     CLICK PROBE");
    for (int i = 0; i < ACTIONS; ++i) {
        Box b = scaled(buttons[i], w, h);
        COLORREF color = i == RESIZE ? (s->refused ? RGB(175, 70, 40) : RGB(95, 65, 165))
                                    : (v == (i + 1) * 0.25f ? RGB(0, 116, 92) : RGB(50, 75, 110));
        fill(dc, b, i == s->mouse.pressed ? RGB(142, 90, 15) : color);
        label(dc, b, i != RESIZE ? labels[i] : s->rect.right == WIDTH ? L"150%" : L"100%");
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

static LRESULT CALLBACK editor_proc(HWND win, UINT msg, WPARAM wp, LPARAM lp) {
    Instance *s = (Instance *)GetWindowLongPtrW(win, GWLP_USERDATA);
    if (msg == WM_NCCREATE) {
        s = ((CREATESTRUCTW *)lp)->lpCreateParams;
        SetWindowLongPtrW(win, GWLP_USERDATA, (LONG_PTR)s);
        s->window = win;
    }
    if (!s) return DefWindowProcW(win, msg, wp, lp);
    RECT client;
    switch (msg) {
    // Distinct parameter values prove which HWND received the key.
    case WM_KEYDOWN:
        if (wp == VK_SPACE || wp == 'A') {
            activate(s, wp == VK_SPACE ? THREE_QUARTERS : QUARTER);
            InvalidateRect(win, NULL, FALSE);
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
            if (id == RESIZE) {
                s->refused = !activate(s, id);
                if (!s->refused && s->window == win) {
                    SetWindowPos(win, NULL, 0, 0, s->rect.right, s->rect.bottom,
                                 SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
                }
            } else if (id != NONE) {
                activate(s, id);
            }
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

static int editor_close(Instance *s) {
    if (s->window && !DestroyWindow(s->window)) return 0;
    if (s->klass && !UnregisterClassW(MAKEINTATOM(s->klass), MODULE)) return 0;
    s->klass = 0;
    return 1;
}

static int editor_open(Instance *s, void *parent) {
    if (!IsWindow((HWND)parent) || s->window || !editor_close(s)) return 0;
    WCHAR name[] = L"LabClickProbeA";
    name[sizeof(name) / sizeof(*name) - 2] += (WCHAR)(s - pool);
    WNDCLASSW cls = {0};
    cls.hInstance = MODULE;
    cls.lpszClassName = name;
    cls.lpfnWndProc = editor_proc;
    cls.hCursor = LoadCursorW(NULL, MAKEINTRESOURCEW(32512));
    s->klass = RegisterClassW(&cls);
    if (!s->klass) return 0;
    s->mouse = (Pointer){.pressed = NONE};
    s->refused = 0;
    if (!CreateWindowExW(0, MAKEINTATOM(s->klass), L"Lab Click Probe", WS_CHILD | WS_VISIBLE,
                         0, 0, s->rect.right, s->rect.bottom, (HWND)parent, NULL, MODULE, s)) {
        editor_close(s);
        return 0;
    }
    return 1;
}

static void editor_idle(Instance *s) {
    if (s->window && s->painted != get(&s->descriptor.effect, 0)) InvalidateRect(s->window, NULL, FALSE);
}
