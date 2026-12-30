// AMF's C++ interfaces stay on this side of the ABI. No driver redistributables.
#define NOMINMAX
#include <windows.h>
#include <d3d11.h>
#include <wrl/client.h>
#include <memory>
#include <cstring>
#include "core/Factory.h"
#include "components/VideoEncoderAV1.h"
#include "components/VideoEncoderVCE.h"

using namespace amf;
using Microsoft::WRL::ComPtr;

struct Encoder {
    ComPtr<ID3D11Device> device;
    AMFContextPtr context;
    AMFComponentPtr component;
    AMFBufferPtr packet;
    int w, h;
    bool av1;

    ~Encoder() {
        packet.Release();
        if (component) component->Terminate();
        component.Release();
        if (context) context->Terminate();
    }

    bool bitrate(int rate) {
        return component->SetProperty(av1 ? AMF_VIDEO_ENCODER_AV1_TARGET_BITRATE :
            AMF_VIDEO_ENCODER_TARGET_BITRATE, amf_int64(rate)) == AMF_OK;
    }

    bool init(AMFFactory* factory, IDXGIAdapter* adapter, int fps, int rate) {
        if (FAILED(D3D11CreateDevice(adapter, D3D_DRIVER_TYPE_UNKNOWN, nullptr, 0,
            nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, nullptr))) return false;
        if (factory->CreateContext(&context) != AMF_OK ||
            context->InitDX11(device.Get()) != AMF_OK ||
            factory->CreateComponent(context, av1 ? AMFVideoEncoder_AV1 : AMFVideoEncoderVCE_AVC,
                &component) != AMF_OK) return false;
        const auto size = AMFConstructSize(w, h);
        const auto timing = AMFConstructRate(fps, 1);
        auto set = [&](const wchar_t* key, auto value) {
            return component->SetProperty(key, value) == AMF_OK;
        };
        if (av1) {
            if (!set(AMF_VIDEO_ENCODER_AV1_USAGE, AMF_VIDEO_ENCODER_AV1_USAGE_ULTRA_LOW_LATENCY) ||
                !set(AMF_VIDEO_ENCODER_AV1_FRAMESIZE, size) ||
                !set(AMF_VIDEO_ENCODER_AV1_FRAMERATE, timing) ||
                !set(AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD, AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_CBR) ||
                !set(AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_MODE, AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_MODE_KEY_FRAME_ALIGNED))
                return false;
            set(AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE, AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE_NO_RESTRICTIONS);
            set(AMF_VIDEO_ENCODER_AV1_GOP_SIZE, fps * 3);
            set(AMF_VIDEO_ENCODER_AV1_B_PIC_PATTERN, 0);
            set(AMF_VIDEO_ENCODER_AV1_QUERY_TIMEOUT, 10);
        } else {
            if (!set(AMF_VIDEO_ENCODER_USAGE, AMF_VIDEO_ENCODER_USAGE_ULTRA_LOW_LATENCY) ||
                !set(AMF_VIDEO_ENCODER_PROFILE, AMF_VIDEO_ENCODER_PROFILE_BASELINE) ||
                !set(AMF_VIDEO_ENCODER_FRAMESIZE, size) ||
                !set(AMF_VIDEO_ENCODER_FRAMERATE, timing) ||
                !set(AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD, AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_CBR))
                return false;
            set(AMF_VIDEO_ENCODER_B_PIC_PATTERN, 0);
            set(AMF_VIDEO_ENCODER_IDR_PERIOD, fps * 3);
            set(AMF_VIDEO_ENCODER_LOWLATENCY_MODE, true);
            set(AMF_VIDEO_ENCODER_QUERY_TIMEOUT, 10);
        }
        return bitrate(rate) && component->Init(AMF_SURFACE_NV12, w, h) == AMF_OK;
    }
};

extern "C" Encoder* sivryn_amf_open(int av1, int w, int h, int fps, int rate) noexcept {
    try {
        // Keep the module resident while any encoder or driver thread may use it.
        static const auto dll = LoadLibraryExW(AMF_DLL_NAME, nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!dll) return nullptr;
        auto init = reinterpret_cast<AMFInit_Fn>(GetProcAddress(dll, AMF_INIT_FUNCTION_NAME));
        AMFFactory* factory = nullptr;
        if (!init || init(AMF_MAKE_FULL_VERSION(1,4,30,0), &factory) != AMF_OK || !factory) return nullptr;
        ComPtr<IDXGIFactory1> dxgi;
        if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&dxgi)))) return nullptr;
        // The default device can be an unrelated iGPU on hybrid laptops.
        for (UINT i = 0; ; ++i) {
            ComPtr<IDXGIAdapter1> adapter;
            if (FAILED(dxgi->EnumAdapters1(i, &adapter))) break;
            DXGI_ADAPTER_DESC1 desc{};
            if (FAILED(adapter->GetDesc1(&desc)) || desc.VendorId != 0x1002) continue;
            auto e = std::make_unique<Encoder>();
            e->w = w;
            e->h = h;
            e->av1 = av1 != 0;
            if (e->init(factory, adapter.Get(), fps, rate)) return e.release();
        }
    } catch (...) {}
    return nullptr;
}

extern "C" void sivryn_amf_close(Encoder* e) noexcept { delete e; }

extern "C" size_t sivryn_amf_encode(Encoder* e, const unsigned char* y, int sy,
    const unsigned char* u, int su, const unsigned char* v, int sv, int rate,
    amf_int64 pts, int force, const unsigned char** output, int* key) noexcept {
    try {
        if (rate && !e->bitrate(rate)) return 0;
        AMFSurfacePtr surface;
        if (e->context->AllocSurface(AMF_MEMORY_HOST, AMF_SURFACE_NV12, e->w, e->h, &surface) != AMF_OK) return 0;
        auto luma = surface->GetPlaneAt(0);
        auto uv = surface->GetPlaneAt(1);
        if (!luma || !uv || !luma->GetNative() || !uv->GetNative() ||
            luma->GetHPitch() < e->w || uv->GetHPitch() < e->w ||
            luma->GetHeight() < e->h || uv->GetHeight() < e->h/2) return 0;
        for (int j = 0; j < e->h; ++j)
            std::memcpy(static_cast<unsigned char*>(luma->GetNative()) + j*luma->GetHPitch(), y + j*sy, e->w);
        for (int j = 0; j < e->h/2; ++j) {
            auto line = static_cast<unsigned char*>(uv->GetNative()) + j*uv->GetHPitch();
            for (int i = 0; i < e->w/2; ++i) {
                line[2*i] = u[j*su+i];
                line[2*i+1] = v[j*sv+i];
            }
        }
        surface->SetPts(pts);
        if (force) {
            if (e->av1) {
                surface->SetProperty(AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE, AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_KEY);
            } else {
                surface->SetProperty(AMF_VIDEO_ENCODER_FORCE_PICTURE_TYPE, AMF_VIDEO_ENCODER_PICTURE_TYPE_IDR);
                surface->SetProperty(AMF_VIDEO_ENCODER_INSERT_SPS, true);
                surface->SetProperty(AMF_VIDEO_ENCODER_INSERT_PPS, true);
            }
        }
        if (e->component->SubmitInput(surface) != AMF_OK) return 0;
        const auto deadline = GetTickCount64() + 350;
        AMFDataPtr data;
        do {
            auto r = e->component->QueryOutput(&data);
            if (r != AMF_OK && r != AMF_REPEAT) return 0;
            if (data) break;
            Sleep(1);
        } while (GetTickCount64() < deadline);
        if (!data) return 0;
        amf_int64 type = -1;
        if (data->GetProperty(e->av1 ? AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE :
            AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE, &type) != AMF_OK) return 0;
        *key = e->av1 ? type == AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE_KEY : type == AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE_IDR;
        e->packet = AMFBufferPtr(data);
        if (!e->packet) return 0;
        *output = static_cast<const unsigned char*>(e->packet->GetNative());
        return e->packet->GetSize();
    } catch (...) { return 0; }
}
