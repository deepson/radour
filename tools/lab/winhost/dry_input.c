// SPDX-License-Identifier: GPL-3.0-or-later
// Private JACK source. Each successive sample identifies its own position in
// the stream, including across quantum boundaries. Exactly representable at 24 bits.
#include <jack/jack.h>
#include <stdio.h>
#include <unistd.h>

static jack_port_t *port;
static unsigned cursor;
static int process(jack_nframes_t n, void *unused) {
    (void)unused;
    float *out = jack_port_get_buffer(port, n);
    for (jack_nframes_t i = 0; i < n; ++i) {
        out[i] = (float)(cursor + 1) / 1048576.f;
        cursor = (cursor + 1) % 524287;
    }
    return 0;
}
int main(void) {
    jack_client_t *c = jack_client_open("dry-oracle", JackNoStartServer | JackUseExactName, NULL);
    if (!c || jack_get_sample_rate(c) != 48000 || jack_get_buffer_size(c) != 512) return 1;
    port = jack_port_register(c, "signal", JACK_DEFAULT_AUDIO_TYPE, JackPortIsOutput, 0);
    if (!port || jack_set_process_callback(c, process, NULL) || jack_activate(c)) return 2;
    puts(jack_port_name(port));
    fflush(stdout);
    while (getchar() != EOF) {}
    jack_client_close(c);
    return 0;
}
