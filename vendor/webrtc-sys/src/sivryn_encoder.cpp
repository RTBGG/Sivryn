// Sivryn: one low-latency Windows H.264 session per WebRTC simulcast layer.
// WebRTC supplies scaled raw frames, layer-specific rates and keyframe requests.
// Its ordinary encoded callback still handles encryption and RTP.
#include "api/video_codecs/video_encoder_software_fallback_wrapper.h"
#include "api/video/video_frame.h"
#include "api/video/i420_buffer.h"
#include "modules/video_coding/include/video_error_codes.h"
#include "modules/video_coding/include/video_codec_interface.h"
#include <algorithm>
#include <atomic>

namespace livekit_ffi {
namespace {
using Open = void* (*)(int, int, int, int, int);
using Close = void (*)(void*);
using EncodeFrame = size_t (*)(void*, const uint8_t*, int, const uint8_t*, int,
    const uint8_t*, int, int, int64_t, int, const uint8_t**, int*);
struct Driver {
  Open open;
  Close close;
  EncodeFrame encode;
  const char* name;
};
std::atomic<const Driver*> driver{nullptr};
std::atomic<int> sessions{0};

class ScreenEncoder final : public webrtc::VideoEncoder {
 public:
  explicit ScreenEncoder(const Driver* api) : api_(api) {}
  ~ScreenEncoder() override { Release(); }

  int32_t InitEncode(const webrtc::VideoCodec* c, const Settings&) override {
    Release();
    if (!c || c->codecType != webrtc::kVideoCodecH264 ||
        c->numberOfSimulcastStreams > 1 || c->width < 16 || c->height < 16 ||
        c->width > 4096 || c->height > 4096 || ((c->width | c->height) & 1))
      return WEBRTC_VIDEO_CODEC_FALLBACK_SOFTWARE;
    width_ = c->width;
    height_ = c->height;
    if (sessions.fetch_add(1) >= 3) {
      --sessions;
      return WEBRTC_VIDEO_CODEC_FALLBACK_SOFTWARE;
    }
    rate_ = std::clamp<uint32_t>(c->startBitrate, 16, 100000) * 1000;
    handle_ = api_->open(0, width_, height_, std::clamp<uint32_t>(c->maxFramerate, 1, 120), rate_);
    if (!handle_) {
      --sessions;
      return WEBRTC_VIDEO_CODEC_FALLBACK_SOFTWARE;
    }
    applied_ = rate_;
    force_ = true;
    return WEBRTC_VIDEO_CODEC_OK;
  }
  int32_t Release() override {
    if (handle_) {
      api_->close(handle_);
      --sessions;
      handle_ = nullptr;
    }
    return WEBRTC_VIDEO_CODEC_OK;
  }
  int32_t RegisterEncodeCompleteCallback(webrtc::EncodedImageCallback* cb) override {
    callback_ = cb;
    return WEBRTC_VIDEO_CODEC_OK;
  }
  void SetRates(const RateControlParameters& rc) override {
    const auto bps = rc.bitrate.get_sum_bps();
    if (!rate_ && bps) force_ = true;
    rate_ = std::min<uint32_t>(bps, 100000000);
  }
  EncoderInfo GetEncoderInfo() const override {
    EncoderInfo info;
    info.implementation_name = api_->name;
    info.is_hardware_accelerated = true;
    info.has_trusted_rate_controller = true;
    info.supports_simulcast = false;
    info.requested_resolution_alignment = 2;
    info.apply_alignment_to_all_simulcast_layers = true;
    info.preferred_pixel_formats = {webrtc::VideoFrameBuffer::Type::kI420};
    info.scaling_settings = ScalingSettings::kOff;
    return info;
  }
  int32_t Encode(const webrtc::VideoFrame& frame,
                 const std::vector<webrtc::VideoFrameType>* types) override {
    if (!callback_ || !handle_) return WEBRTC_VIDEO_CODEC_UNINITIALIZED;
    if (!rate_ || (types && !types->empty() && (*types)[0] == webrtc::VideoFrameType::kEmptyFrame))
      return WEBRTC_VIDEO_CODEC_OK;
    auto buffer = frame.video_frame_buffer()->ToI420();
    if (!buffer || buffer->width() != width_ || buffer->height() != height_)
      return WEBRTC_VIDEO_CODEC_FALLBACK_SOFTWARE;
    if (types && std::find(types->begin(), types->end(), webrtc::VideoFrameType::kVideoFrameKey) != types->end())
      force_ = true;
    const bool change = std::max(rate_, applied_) - std::min(rate_, applied_) > applied_ / 20;
    const uint8_t* data = nullptr;
    int key = 0;
    const size_t size = api_->encode(handle_, buffer->DataY(), buffer->StrideY(),
        buffer->DataU(), buffer->StrideU(), buffer->DataV(), buffer->StrideV(),
        change ? rate_ : 0, frame.timestamp_us() * 10, force_, &data, &key);
    if (!data || !size || size > 32 * 1024 * 1024 || (force_ && !key))
      return WEBRTC_VIDEO_CODEC_FALLBACK_SOFTWARE;
    if (change) applied_ = rate_;
    webrtc::EncodedImage image;
    image.SetEncodedData(webrtc::EncodedImageBuffer::Create(data, size));
    image._encodedWidth = width_;
    image._encodedHeight = height_;
    image.SetRtpTimestamp(frame.rtp_timestamp());
    image.SetPresentationTimestamp(frame.presentation_timestamp());
    image.SetSimulcastIndex(0);
    image.ntp_time_ms_ = frame.ntp_time_ms();
    image.capture_time_ms_ = frame.render_time_ms();
    image.rotation_ = frame.rotation();
    image.SetColorSpace(frame.color_space());
    image._frameType = key ? webrtc::VideoFrameType::kVideoFrameKey : webrtc::VideoFrameType::kVideoFrameDelta;
    image.content_type_ = webrtc::VideoContentType::SCREENSHARE;
    image.timing_.flags = webrtc::VideoSendTiming::kInvalid;
    webrtc::CodecSpecificInfo info{};
    info.codecType = webrtc::kVideoCodecH264;
    info.end_of_picture = true;
    info.codecSpecific.H264.packetization_mode = webrtc::H264PacketizationMode::NonInterleaved;
    info.codecSpecific.H264.idr_frame = key != 0;
    info.codecSpecific.H264.temporal_idx = webrtc::kNoTemporalIdx;
    force_ = callback_->OnEncodedImage(image, &info).error != webrtc::EncodedImageCallback::Result::OK;
    return WEBRTC_VIDEO_CODEC_OK;
  }

 private:
  const Driver* api_;
  void* handle_ = nullptr;
  webrtc::EncodedImageCallback* callback_ = nullptr;
  int width_ = 0, height_ = 0;
  uint32_t rate_ = 0, applied_ = 0;
  bool force_ = true;
};
} // namespace

extern "C" void sivryn_register_encoder(Open open, Close close, EncodeFrame encode, bool amd) {
  static const Driver api{open, close, encode, amd ? "AMD AMF" : "NVIDIA NVENC"};
  driver.store(&api);
}
bool HasScreenEncoder() { return driver.load() != nullptr; }
std::unique_ptr<webrtc::VideoEncoder> WithScreenEncoder(
    const webrtc::Environment& env, std::unique_ptr<webrtc::VideoEncoder> sw) {
  if (!sw || !HasScreenEncoder()) return sw;
  return webrtc::CreateVideoEncoderSoftwareFallbackWrapper(
      env, std::move(sw), std::make_unique<ScreenEncoder>(driver.load()), false);
}
} // namespace livekit_ffi
