// Windows WebRTC receive path. Runs after frame decryption. Keep decrypted
// codec data in memory and leave packetization, key changes and PLI to WebRTC.
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include "api/video_codecs/video_decoder_software_fallback_wrapper.h"
#include "api/video/i420_buffer.h"
#include "modules/video_coding/include/video_error_codes.h"
#include "rtc_base/logging.h"
#include "libyuv/convert.h"
#include <windows.h>
#include <d3d11_4.h>
#include <dxgi1_6.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mftransform.h>
#include <wrl/client.h>
#include <algorithm>
#include <atomic>
#include <cstdio>
#include <iterator>
#include <deque>
#include <string>

namespace livekit_ffi {
namespace {
using Microsoft::WRL::ComPtr;
std::atomic<bool> enabled{true};
bool available() {
  // On Windows N this code must not call a delay-loaded Media Foundation entry point.
  static const bool ok =
      LoadLibraryExW(L"mfplat.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32) &&
      LoadLibraryExW(L"mf.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
  return ok;
}

void diagnostic(const char* stage, HRESULT hr) {
  RTC_LOG(LS_WARNING) << "D3D11 decode " << stage << " HRESULT " << static_cast<unsigned long>(hr);
  if (GetEnvironmentVariableW(L"SIVRYN_TRACE_DECODER", nullptr, 0))
    fprintf(stderr, "D3D11 decode %s 0x%08lx\n", stage, static_cast<unsigned long>(hr));
}
#define CHECK_MF(op) do { HRESULT hr_ = (op); if (FAILED(hr_)) { diagnostic(#op, hr_); return false; } } while (0)

struct Activations {
  IMFActivate** list = nullptr;
  UINT32 count = 0;
  ~Activations() {
    for (UINT32 i = 0; i < count; ++i) list[i]->Release();
    CoTaskMemFree(list);
  }
};

class WindowsDecoder final : public webrtc::VideoDecoder {
 public:
  explicit WindowsDecoder(bool av1) : av1_(av1) {}
  ~WindowsDecoder() override { Release(); }

  bool Configure(const Settings& settings) override {
    Release();
    if (!enabled.load() || !available()) return false;
    if (FAILED(CoIncrementMTAUsage(&mta_))) return false;
    CHECK_MF(MFStartup(MF_VERSION, MFSTARTUP_LITE));
    started_ = true;
    if (!select_adapter()) return false;
    UINT token;
    CHECK_MF(MFCreateDXGIDeviceManager(&token, &manager_));
    CHECK_MF(manager_->ResetDevice(device_.Get(), token));
    MFT_REGISTER_TYPE_INFO type{MFMediaType_Video, av1_ ? MFVideoFormat_AV1 : MFVideoFormat_H264};
    Activations candidates;
    CHECK_MF(MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER,
                       MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_LOCALMFT | MFT_ENUM_FLAG_SORTANDFILTER,
                       &type, nullptr, &candidates.list, &candidates.count));
    for (UINT32 i = 0; i < candidates.count; ++i) {
      ComPtr<IMFTransform> candidate;
      ComPtr<IMFAttributes> attrs;
      if (FAILED(candidates.list[i]->ActivateObject(IID_PPV_ARGS(&candidate))) ||
          FAILED(candidate->GetAttributes(&attrs)) ||
          !MFGetAttributeUINT32(attrs.Get(), MF_SA_D3D11_AWARE, FALSE)) continue;
      attrs->SetUINT32(MF_LOW_LATENCY, TRUE);
      if (FAILED(candidate->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER,
                                         reinterpret_cast<ULONG_PTR>(manager_.Get())))) continue;
      transform_ = candidate;
      break;
    }
    if (!transform_) {
      diagnostic(av1_ ? "AV1 transform unavailable" : "H264 transform unavailable", E_NOINTERFACE);
      return false;
    }
    if (settings.max_render_resolution().Valid()) {
      width_ = settings.max_render_resolution().Width();
      height_ = settings.max_render_resolution().Height();
    }
    return true;
  }

  int32_t RegisterDecodeCompleteCallback(webrtc::DecodedImageCallback* callback) override {
    callback_ = callback;
    return WEBRTC_VIDEO_CODEC_OK;
  }
  int32_t Release() override {
    if (transform_) {
      transform_->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
      transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
      transform_->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
      transform_.Reset();
    }
    frames_.clear();
    stage_.Reset();
    manager_.Reset();
    context_.Reset();
    device_.Reset();
    input_set_ = false;
    clock_started_ = false;
    width_ = height_ = 0;
    if (started_) MFShutdown();
    started_ = false;
    if (mta_) CoDecrementMTAUsage(mta_);
    mta_ = nullptr;
    return WEBRTC_VIDEO_CODEC_OK;
  }

  DecoderInfo GetDecoderInfo() const override {
    DecoderInfo info;
    info.implementation_name = "D3D11 DXVA " + vendor_;
    info.is_hardware_accelerated = true;
    return info;
  }

  int32_t Decode(const webrtc::EncodedImage& image, bool, int64_t) override {
    if (!callback_ || !transform_ || !image.data() || !image.size() ||
        image.size() > 32 * 1024 * 1024 || !enabled.load())
      return WEBRTC_VIDEO_CODEC_FALLBACK_SOFTWARE;
    if (!input_set_ && !start(image)) return WEBRTC_VIDEO_CODEC_FALLBACK_SOFTWARE;
    if (!submit(image)) return WEBRTC_VIDEO_CODEC_FALLBACK_SOFTWARE;
    // A transform may buffer output or renegotiate size. Never resubmit the
    // same input, and keep a strict bound on latency and allocation.
    for (int i = 0; i < 12; ++i) {
      MFT_OUTPUT_DATA_BUFFER out{};
      DWORD state = 0;
      HRESULT hr = transform_->ProcessOutput(0, 1, &out, &state);
      if (out.pEvents) out.pEvents->Release();
      ComPtr<IMFSample> sample;
      sample.Attach(out.pSample);
      if (hr == MF_E_TRANSFORM_NEED_MORE_INPUT) {
        if (frames_.size() < 8) return WEBRTC_VIDEO_CODEC_OK;
        diagnostic("decoder stalled", hr);
        break;
      }
      if (hr == MF_E_TRANSFORM_STREAM_CHANGE) {
        if (output_type()) continue;
        break;
      }
      if (FAILED(hr) || !sample || !deliver(sample.Get())) {
        diagnostic("no decoder surface", hr);
        break;
      }
    }
    return WEBRTC_VIDEO_CODEC_FALLBACK_SOFTWARE;
  }

 private:
  bool select_adapter() {
    ComPtr<IDXGIFactory1> factory;
    CHECK_MF(CreateDXGIFactory1(IID_PPV_ARGS(&factory)));
    for (UINT i = 0; i < 16; ++i) {
      ComPtr<IDXGIAdapter1> adapter;
      if (FAILED(factory->EnumAdapters1(i, &adapter))) break;
      DXGI_ADAPTER_DESC1 desc{};
      if (FAILED(adapter->GetDesc1(&desc)) || (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE)) continue;
      ComPtr<ID3D11Device> device;
      ComPtr<ID3D11DeviceContext> context;
      if (FAILED(D3D11CreateDevice(adapter.Get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr,
          D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT, nullptr, 0,
          D3D11_SDK_VERSION, &device, nullptr, &context))) continue;
      ComPtr<ID3D11VideoDevice> video;
      ComPtr<ID3D11Multithread> threads;
      if (FAILED(device.As(&video)) || FAILED(context.As(&threads))) continue;
      BOOL nv12 = FALSE;
      auto profile = av1_ ? D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0 : D3D11_DECODER_PROFILE_H264_VLD_NOFGT;
      if (FAILED(video->CheckVideoDecoderFormat(&profile, DXGI_FORMAT_NV12, &nv12)) || !nv12) continue;
      threads->SetMultithreadProtected(TRUE);
      device_ = device;
      context_ = context;
      vendor_ = desc.VendorId == 0x10de ? "NVIDIA" : desc.VendorId == 0x1002 ? "AMD" :
                desc.VendorId == 0x8086 ? "Intel" : "GPU";
      return true;
    }
    diagnostic("adapter unavailable", E_NOINTERFACE);
    return false;
  }

  static bool valid(UINT w, UINT h) {
    return w >= 2 && h >= 2 && w <= 4096 && h <= 4096 && !(w & 1) && !(h & 1);
  }
  bool start(const webrtc::EncodedImage& image) {
    if (image._encodedWidth && image._encodedHeight) {
      width_ = image._encodedWidth;
      height_ = image._encodedHeight;
    }
    ComPtr<IMFMediaType> type;
    CHECK_MF(MFCreateMediaType(&type));
    CHECK_MF(type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video));
    CHECK_MF(type->SetGUID(MF_MT_SUBTYPE, av1_ ? MFVideoFormat_AV1 : MFVideoFormat_H264));
    if (width_ && height_) {
      if (!valid(width_, height_)) return false;
      CHECK_MF(MFSetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, width_, height_));
    }
    CHECK_MF(type->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive));
    CHECK_MF(MFSetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, 60, 1));
    CHECK_MF(transform_->SetInputType(0, type.Get(), 0));
    if (!output_type()) return false;
    CHECK_MF(transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0));
    CHECK_MF(transform_->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0));
    input_set_ = true;
    return true;
  }

  bool output_type() {
    for (DWORD i = 0; i < 32; ++i) {
      ComPtr<IMFMediaType> type;
      GUID guid{};
      if (FAILED(transform_->GetOutputAvailableType(0, i, &type))) break;
      if (FAILED(type->GetGUID(MF_MT_SUBTYPE, &guid)) || guid != MFVideoFormat_NV12) continue;
      CHECK_MF(transform_->SetOutputType(0, type.Get(), 0));
      MFT_OUTPUT_STREAM_INFO info{};
      CHECK_MF(transform_->GetOutputStreamInfo(0, &info));
      if (!(info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES))) break;
      UINT32 w = 0, h = 0;
      if (SUCCEEDED(MFGetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, &w, &h)) && w && h) {
        width_ = w;
        height_ = h;
      }
      MFVideoArea area{};
      if (SUCCEEDED(type->GetBlob(MF_MT_MINIMUM_DISPLAY_APERTURE, reinterpret_cast<BYTE*>(&area), sizeof(area), nullptr)) &&
          area.Area.cx > 0 && area.Area.cy > 0) {
        if (area.OffsetX.value || area.OffsetY.value) return false;
        width_ = area.Area.cx;
        height_ = area.Area.cy;
      }
      stage_.Reset();
      return true;
    }
    diagnostic("no NV12 output", MF_E_INVALIDMEDIATYPE);
    return false;
  }

  bool submit(const webrtc::EncodedImage& image) {
    ComPtr<IMFSample> sample;
    ComPtr<IMFMediaBuffer> buffer;
    DWORD size = static_cast<DWORD>(image.size());
    CHECK_MF(MFCreateSample(&sample));
    CHECK_MF(MFCreateMemoryBuffer(size, &buffer));
    BYTE* data;
    CHECK_MF(buffer->Lock(&data, nullptr, nullptr));
    memcpy(data, image.data(), size);
    CHECK_MF(buffer->Unlock());
    CHECK_MF(buffer->SetCurrentLength(size));
    CHECK_MF(sample->AddBuffer(buffer.Get()));
    if (image.IsKey()) sample->SetUINT32(MFSampleExtension_CleanPoint, TRUE);
    const auto stamp = image.RtpTimestamp();
    if (frames_.empty() && !clock_started_) {
      clock_started_ = true;
      pts_ = 0;
    } else {
      pts_ += static_cast<int32_t>(stamp - previous_) * 10000000LL / 90000;
    }
    previous_ = stamp;
    CHECK_MF(sample->SetSampleTime(pts_));
    CHECK_MF(sample->SetSampleDuration(10000000 / 60));
    CHECK_MF(transform_->ProcessInput(0, sample.Get(), 0));
    frames_.emplace_back(pts_, stamp);
    return true;
  }

  bool deliver(IMFSample* sample) {
    if (frames_.empty() || !valid(width_, height_)) return false;
    ComPtr<IMFMediaBuffer> buffer;
    ComPtr<IMFDXGIBuffer> dxgi;
    ComPtr<ID3D11Texture2D> texture;
    CHECK_MF(sample->GetBufferByIndex(0, &buffer));
    CHECK_MF(buffer.As(&dxgi));
    CHECK_MF(dxgi->GetResource(IID_PPV_ARGS(&texture)));
    UINT index;
    CHECK_MF(dxgi->GetSubresourceIndex(&index));
    D3D11_TEXTURE2D_DESC desc{};
    texture->GetDesc(&desc);
    if (desc.Format != DXGI_FORMAT_NV12 || !(desc.BindFlags & D3D11_BIND_DECODER) ||
        desc.Width < width_ || desc.Height < height_ || index >= desc.ArraySize ||
        desc.Width > 8192 || desc.Height > 8192 || desc.MipLevels != 1) return false;
    if (!stage_) {
      desc.Usage = D3D11_USAGE_STAGING;
      desc.ArraySize = 1;
      desc.BindFlags = desc.MiscFlags = 0;
      desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
      CHECK_MF(device_->CreateTexture2D(&desc, nullptr, &stage_));
    }
    D3D11_TEXTURE2D_DESC staging{};
    stage_->GetDesc(&staging);
    if (staging.Width != desc.Width || staging.Height != desc.Height) return false;
    context_->CopySubresourceRegion(stage_.Get(), 0, 0, 0, 0, texture.Get(), index, nullptr);
    D3D11_MAPPED_SUBRESOURCE map{};
    CHECK_MF(context_->Map(stage_.Get(), 0, D3D11_MAP_READ, 0, &map));
    auto pixels = webrtc::I420Buffer::Create(width_, height_);
    auto y = static_cast<const uint8_t*>(map.pData);
    int status = libyuv::NV12ToI420(y, map.RowPitch, y + desc.Height * map.RowPitch, map.RowPitch,
          pixels->MutableDataY(), pixels->StrideY(), pixels->MutableDataU(), pixels->StrideU(),
          pixels->MutableDataV(), pixels->StrideV(), width_, height_);
    context_->Unmap(stage_.Get(), 0);
    if (status) return false;
    LONGLONG pts;
    auto match = frames_.begin();
    if (SUCCEEDED(sample->GetSampleTime(&pts))) {
      auto found = std::find_if(frames_.begin(), frames_.end(), [pts](auto p) { return p.first == pts; });
      if (found != frames_.end()) match = found;
    }
    auto frame = webrtc::VideoFrame::Builder().set_video_frame_buffer(pixels)
        .set_timestamp_rtp(match->second).build();
    frames_.erase(frames_.begin(), std::next(match));
    callback_->Decoded(frame);
    return true;
  }

  bool av1_;
  std::string vendor_;
  bool started_ = false, input_set_ = false, clock_started_ = false;
  CO_MTA_USAGE_COOKIE mta_ = nullptr;
  UINT width_ = 0, height_ = 0;
  int64_t pts_ = 0;
  uint32_t previous_ = 0;
  webrtc::DecodedImageCallback* callback_ = nullptr;
  std::deque<std::pair<int64_t, uint32_t>> frames_;
  ComPtr<ID3D11Device> device_;
  ComPtr<ID3D11DeviceContext> context_;
  ComPtr<IMFDXGIDeviceManager> manager_;
  ComPtr<IMFTransform> transform_;
  ComPtr<ID3D11Texture2D> stage_;
};
#undef CHECK_MF
}  // namespace

extern "C" void sivryn_hardware_decode(bool allow) { enabled.store(allow); }

std::unique_ptr<webrtc::VideoDecoder> WithWindowsDecoder(
    const webrtc::Environment& env, std::unique_ptr<webrtc::VideoDecoder> sw, bool av1) {
  if (!sw || !enabled.load()) return sw;
  return webrtc::CreateVideoDecoderSoftwareFallbackWrapper(
      env, std::move(sw), std::make_unique<WindowsDecoder>(av1));
}
}  // namespace livekit_ffi
