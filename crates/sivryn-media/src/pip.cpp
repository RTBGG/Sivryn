// A tool window on its own message thread. The caller owns the current
// frame and only lends it during sivryn_pip_step (including modal sizing).
#define NOMINMAX
#include <windows.h>
#include <algorithm>
#include <cstdio>
#include <string>
#pragma comment(lib, "advapi32.lib")
static constexpr WCHAR pipPath[]=L"Software\\Sivryn\\PiP";

namespace {
struct Player {
    HWND window{};
    RECT restored{};
    bool pinned = true, full = false, remember=false;
    int volume = 100, unmute = 100;
    const unsigned char *pixels{};
    int width{}, height{};
    void title() {
        wchar_t text[150];
        swprintf_s(text, L"Sivryn   %d%%   +/-   M   T [%s]   F11", volume, pinned ? L"ON" : L"OFF");
        SetWindowTextW(window, text);
    }
    void fullscreen() {
        full = !full;
        RECT rc = restored;
        if (full) {
            GetWindowRect(window, &restored);
            MONITORINFO info{sizeof(MONITORINFO)};
            GetMonitorInfoW(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST), &info);
            rc = info.rcMonitor;
        }
        SetWindowLongPtrW(window, GWL_STYLE, (full ? WS_POPUP : WS_OVERLAPPEDWINDOW) | (IsWindowVisible(window) ? WS_VISIBLE : 0));
        SetWindowPos(window, nullptr, rc.left, rc.top, rc.right-rc.left, rc.bottom-rc.top,
                     SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    void paint() {
        PAINTSTRUCT ps{};
        HDC dc = BeginPaint(window, &ps);
        RECT r{};
        GetClientRect(window, &r);
        draw(dc,r);
        EndPaint(window, &ps);
    }
    void draw(HDC dc,RECT r) {
        if (pixels && width && height && r.right && r.bottom) {
            double scale = std::min(double(r.right)/width, double(r.bottom)/height);
            int w = int(width*scale + .5), h = int(height*scale + .5);
            int x = (r.right-w)/2, y = (r.bottom-h)/2;
            BITMAPV4HEADER bitmap{};
            bitmap.bV4Size = sizeof(bitmap);
            bitmap.bV4Width = width;
            bitmap.bV4Height = -height;
            bitmap.bV4Planes = 1;
            bitmap.bV4BitCount = 32;
            bitmap.bV4V4Compression = BI_BITFIELDS;
            bitmap.bV4RedMask = 255;
            bitmap.bV4GreenMask = 65280;
            bitmap.bV4BlueMask = 16711680;
            SetStretchBltMode(dc, HALFTONE);
            SetBrushOrgEx(dc, 0, 0, nullptr);
            StretchDIBits(dc, x,y,w,h, 0,0,width,height, pixels,
                          reinterpret_cast<BITMAPINFO*>(&bitmap), DIB_RGB_COLORS, SRCCOPY);
            ExcludeClipRect(dc, x,y,x+w,y+h);
        }
        FillRect(dc, &r, (HBRUSH)GetStockObject(BLACK_BRUSH));
    }
};
LRESULT CALLBACK procedure(HWND wnd, UINT msg, WPARAM wp, LPARAM lp) {
    auto p = reinterpret_cast<Player*>(GetWindowLongPtrW(wnd, GWLP_USERDATA));
    if (msg == WM_NCCREATE) {
        p = static_cast<Player*>(reinterpret_cast<CREATESTRUCTW*>(lp)->lpCreateParams);
        p->window = wnd;
        SetWindowLongPtrW(wnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(p));
    }
    if (!p) return DefWindowProcW(wnd,msg,wp,lp);
    switch (msg) {
    case WM_EXITSIZEMOVE: {
        RECT r{};
        if(p->remember && !p->full && !IsIconic(wnd) && !IsZoomed(wnd) && GetWindowRect(wnd,&r))
            RegSetKeyValueW(HKEY_CURRENT_USER,pipPath,L"Bounds",REG_BINARY,&r,sizeof(r));
        return 0;
    }
    case WM_NCDESTROY: p->window = nullptr; break;
    case WM_ERASEBKGND: return 1;
    case WM_PAINT: p->paint(); return 0;
    case WM_LBUTTONDBLCLK: p->fullscreen(); return 0;
    case WM_RBUTTONUP: wp = 'T'; [[fallthrough]];
    case WM_MOUSEWHEEL:
    case WM_KEYDOWN:
        if (msg == WM_MOUSEWHEEL) wp = GET_WHEEL_DELTA_WPARAM(wp)>0 ? VK_ADD : VK_SUBTRACT;
        if (wp == VK_F11 || (wp == VK_ESCAPE && p->full)) p->fullscreen();
        else if (wp == 'T') {
            p->pinned = !p->pinned;
            SetWindowPos(wnd, p->pinned ? HWND_TOPMOST : HWND_NOTOPMOST, 0,0,0,0,
                         SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        } else if (wp == 'M') {
            if (p->volume) { p->unmute=p->volume; p->volume=0; }
            else p->volume = p->unmute;
        } else if (wp == VK_ADD || wp == VK_OEM_PLUS) p->volume = std::min(200,p->volume+5);
        else if (wp == VK_SUBTRACT || wp == VK_OEM_MINUS) p->volume = std::max(0,p->volume-5);
        p->title();
        return 0;
    }
    return DefWindowProcW(wnd,msg,wp,lp);
}
}
extern "C" Player* sivryn_pip_create(int volume, bool hidden) {
    WNDCLASSW cls{};
    cls.hInstance = GetModuleHandleW(nullptr);
    cls.lpfnWndProc = procedure;
    cls.lpszClassName = L"SivrynStreamPlayer";
    cls.style = CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW;
    cls.hCursor = LoadCursorW(nullptr, MAKEINTRESOURCEW(32512));
    if (!RegisterClassW(&cls) && GetLastError()!=ERROR_CLASS_ALREADY_EXISTS) return nullptr;
    auto p = new Player{};
    p->volume = volume;
    if (!CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, cls.lpszClassName, L"Sivryn",
                         WS_OVERLAPPEDWINDOW,CW_USEDEFAULT,CW_USEDEFAULT,640,390,
                         nullptr,nullptr,cls.hInstance,p)) { delete p; return nullptr; }
    p->title();
    if (!hidden) {
        p->remember=true;
        RECT rc{}; DWORD len=sizeof(rc);
        if(RegGetValueW(HKEY_CURRENT_USER,pipPath,L"Bounds",RRF_RT_REG_BINARY,nullptr,&rc,&len)==ERROR_SUCCESS
           && len==sizeof(rc) && rc.right>rc.left+160LL && rc.bottom>rc.top+110LL
           && rc.right<rc.left+16000LL && rc.bottom<rc.top+16000LL && MonitorFromRect(&rc,MONITOR_DEFAULTTONULL))
            SetWindowPos(p->window,nullptr,rc.left,rc.top,rc.right-rc.left,rc.bottom-rc.top,SWP_NOACTIVATE|SWP_NOZORDER);
        ShowWindow(p->window,SW_SHOWNOACTIVATE);
    }
    return p;
}
extern "C" int sivryn_pip_step(Player* p, const unsigned char* pixels, int w, int h, bool changed, int volume) {
    if (!p->window) return -1;
    if (volume >= 0 && volume != p->volume) { p->volume = volume; p->title(); }
    p->pixels = pixels;
    p->width = w;
    p->height = h;
    if (changed) InvalidateRect(p->window, nullptr, FALSE);
    MSG msg;
    while (p->window && PeekMessageW(&msg,nullptr,0,0,PM_REMOVE)) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    p->pixels = nullptr;
    return p->window ? p->volume : -1;
}
extern "C" void sivryn_pip_destroy(Player* p) {
    if (p->window) DestroyWindow(p->window);
    delete p;
}
extern "C" bool sivryn_pip_probe() {
    auto p = sivryn_pip_create(100,true);
    if (!p) return false;
    SendMessageW(p->window, WM_KEYDOWN, VK_ADD,0);
    SendMessageW(p->window, WM_KEYDOWN, 'T',0);
    SendMessageW(p->window, WM_LBUTTONDBLCLK,0,0);
    bool ok = p->full && !p->pinned && p->volume == 105;
    SendMessageW(p->window, WM_KEYDOWN, VK_ESCAPE,0);
    SendMessageW(p->window, WM_KEYDOWN, 'M',0);
    ok = ok && !p->full && !p->volume;
    // Verify RGBA channel order, vertical orientation and margins without displaying a window.
    HDC dc = CreateCompatibleDC(nullptr);
    BITMAPINFO info{};
    info.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    info.bmiHeader.biWidth = 4;
    info.bmiHeader.biHeight = -2;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    void* bits = nullptr;
    HBITMAP image = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &bits, nullptr, 0);
    auto old = SelectObject(dc,image);
    const unsigned char pixels[] = {255,0,0,255,255,0,0,255,0,0,255,255,0,0,255,255};
    p->pixels = pixels;
    p->width = p->height = 2;
    p->draw(dc,RECT{0,0,4,2});
    SelectClipRgn(dc,nullptr);
    ok = ok && GetPixel(dc,1,0) == RGB(255,0,0) && GetPixel(dc,2,1) == RGB(0,0,255)
            && GetPixel(dc,0,1) == RGB(0,0,0);
    SelectObject(dc,old);
    DeleteObject(image);
    DeleteDC(dc);
    SendMessageW(p->window, WM_CLOSE,0,0);
    ok = ok && !p->window;
    sivryn_pip_destroy(p);
    return ok;
}

// A normal, click-through tool window. No hooks into games or their renderers.
namespace {
struct VoicePanel {
    HWND hwnd{};
    std::wstring names;
    int line=34;
    void paint(){
        PAINTSTRUCT ps;
        auto dc=BeginPaint(hwnd,&ps);
        RECT rc; GetClientRect(hwnd,&rc);
        auto bg=CreateSolidBrush(RGB(20,22,32)); FillRect(dc,&rc,bg); DeleteObject(bg);
        auto font=CreateFontW(-line/2,0,0,0,FW_SEMIBOLD,FALSE,FALSE,FALSE,DEFAULT_CHARSET,0,0,CLEARTYPE_QUALITY,0,L"Segoe UI");
        auto old=SelectObject(dc,font); SetBkMode(dc,TRANSPARENT);
        size_t start=0;
        for(int y=0;y<rc.bottom && start<names.size();y+=line){
            auto end=names.find(L'\n',start);
            auto text=names.substr(start,end-start);
            const auto color=text[0]==L'+'?RGB(73,228,154):RGB(170,178,204);
            auto badge=CreateSolidBrush(color);auto prev=SelectObject(dc,badge);
            Ellipse(dc,6,y+3,line,y+line-3);SelectObject(dc,prev);DeleteObject(badge);
            RECT icon{6,y+2,line,y+line-2};
            SetTextColor(dc,RGB(14,17,26));
            if(text.size()>1) DrawTextW(dc,text.c_str()+1,1,&icon,DT_CENTER|DT_VCENTER|DT_SINGLELINE|DT_NOPREFIX);
            RECT label{line+8,y,rc.right-8,y+line};
            SetTextColor(dc,color);
            DrawTextW(dc,text.c_str()+1,-1,&label,DT_SINGLELINE|DT_END_ELLIPSIS|DT_NOPREFIX|DT_VCENTER);
            if(end==std::wstring::npos) break;
            start=end+1;
        }
        SelectObject(dc,old);DeleteObject(font);
        EndPaint(hwnd,&ps);
    }
};
LRESULT CALLBACK voiceProc(HWND wnd,UINT msg,WPARAM wp,LPARAM lp){
    auto p=reinterpret_cast<VoicePanel*>(GetWindowLongPtrW(wnd,GWLP_USERDATA));
    if(msg==WM_NCCREATE){
        p=static_cast<VoicePanel*>(reinterpret_cast<CREATESTRUCTW*>(lp)->lpCreateParams);
        p->hwnd=wnd;SetWindowLongPtrW(wnd,GWLP_USERDATA,reinterpret_cast<LONG_PTR>(p));
    }
    if(msg==WM_NCHITTEST) return HTTRANSPARENT;
    if(msg==WM_CLOSE){ShowWindow(wnd,SW_HIDE);return 0;}
    if(p && msg==WM_PAINT){p->paint();return 0;}
    return DefWindowProcW(wnd,msg,wp,lp);
}
}
extern "C" VoicePanel* sivryn_overlay(VoicePanel* p,const wchar_t* text,int corner,int scale,int alpha){
    if(!text || !*text){
        if(p){DestroyWindow(p->hwnd);delete p;}
        return nullptr;
    }
    if(!p){
        WNDCLASSW cls{};cls.hInstance=GetModuleHandleW(nullptr);cls.lpfnWndProc=voiceProc;cls.lpszClassName=L"SivrynVoicePanel";
        if(!RegisterClassW(&cls)&&GetLastError()!=ERROR_CLASS_ALREADY_EXISTS)return nullptr;
        p=new VoicePanel{};
        if(!CreateWindowExW(WS_EX_LAYERED|WS_EX_TRANSPARENT|WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE|WS_EX_TOPMOST,
            cls.lpszClassName,L"Sivryn",WS_POPUP,0,0,0,0,nullptr,nullptr,cls.hInstance,p)){delete p;return nullptr;}
        SetWindowDisplayAffinity(p->hwnd,0x11);
    }
    p->names=text;p->line=34*scale/100;
    MONITORINFO info{}; info.cbSize=sizeof(info);
    GetMonitorInfoW(MonitorFromWindow(GetForegroundWindow(),MONITOR_DEFAULTTOPRIMARY),&info);
    auto r=info.rcWork;
    int w=285*scale/100,h=static_cast<int>(1+std::count(p->names.begin(),p->names.end(),L'\n'))*p->line;
    SetLayeredWindowAttributes(p->hwnd,0,BYTE(alpha*255/100),LWA_ALPHA);
    SetWindowPos(p->hwnd,HWND_TOPMOST,(corner&1)?r.right-w-18:r.left+18,(corner&2)?r.bottom-h-18:r.top+18,w,h,SWP_NOACTIVATE|SWP_SHOWWINDOW);
    InvalidateRect(p->hwnd,nullptr,FALSE);UpdateWindow(p->hwnd);return p;
}
extern "C" bool sivryn_minimized(uint64_t id){return IsIconic(reinterpret_cast<HWND>(id))!=0;}
extern "C" bool sivryn_app(uint64_t id,wchar_t* out){
    DWORD pid=0;
    GetWindowThreadProcessId(id?reinterpret_cast<HWND>(id):GetForegroundWindow(),&pid);
    HANDLE proc=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,pid);
    if(!proc)return false;
    wchar_t path[1024]{};DWORD len=1024;
    bool ok=QueryFullProcessImageNameW(proc,0,path,&len)!=0;CloseHandle(proc);
    if(!ok)return false;
    const auto name=wcsrchr(path,L'\\');
    return name && wcscpy_s(out,260,name+1)==0;
}
