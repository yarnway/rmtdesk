#include "rmtdesk_hal.h"

struct RmtdeskAudioCapturer { int dummy; };
struct RmtdeskAudioPlayer { int dummy; };

RmtdeskAudioCapturer* rmtdesk_audio_capture_create(void) { return NULL; }
void rmtdesk_audio_capture_destroy(RmtdeskAudioCapturer* cap) { (void)cap; }
int32_t rmtdesk_audio_capture_read(RmtdeskAudioCapturer* cap, int16_t* out_samples, uint32_t max_frames, uint32_t* out_frames) {
    (void)cap; (void)out_samples; (void)max_frames; (void)out_frames;
    return RMTDESK_ERR_PLATFORM;
}

RmtdeskAudioPlayer* rmtdesk_audio_player_create(void) { return NULL; }
void rmtdesk_audio_player_destroy(RmtdeskAudioPlayer* player) { (void)player; }
int32_t rmtdesk_audio_player_write(RmtdeskAudioPlayer* player, const int16_t* samples, uint32_t frame_count, float volume) {
    (void)player; (void)samples; (void)frame_count; (void)volume;
    return RMTDESK_ERR_PLATFORM;
}
