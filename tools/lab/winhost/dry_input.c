// SPDX-License-Identifier: GPL-3.0-or-later
// Private JACK source. Each successive sample identifies its own position in
// the stream, including across quantum boundaries. Exactly representable at 24 bits.
#include <jack/jack.h>
#include <stdio.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <unistd.h>

static jack_port_t *port;
static unsigned cursor;
_Static_assert(ATOMIC_INT_LOCK_FREE == 2, "lock-free counters required");
static atomic_uint xruns, frames, changed_quantum;
static unsigned quantum;
static int xrun(void *unused) {
    (void)unused;
    atomic_fetch_add_explicit(&xruns, 1, memory_order_relaxed);
    return 0;
}
static int process(jack_nframes_t n, void *unused) {
    (void)unused;
    float *out = jack_port_get_buffer(port, n);
    if (n != quantum) atomic_store_explicit(&changed_quantum, n, memory_order_relaxed);
    for (jack_nframes_t i = 0; i < n; ++i) {
        out[i] = (float)(cursor + 1) / 1048576.f;
        cursor = (cursor + 1) % 524287;
    }
    atomic_fetch_add_explicit(&frames, n, memory_order_relaxed);
    return 0;
}
int main(int argc, char **argv) {
    char *end = NULL;
    unsigned long requested = argc == 2 ? strtoul(argv[1], &end, 10) : 512;
    if (argc > 2 || (end && *end) || requested < 64 || requested > 1024 || (requested & (requested - 1))) return 1;
    quantum = (unsigned)requested;
    jack_client_t *c = jack_client_open("dry-oracle", JackNoStartServer | JackUseExactName, NULL);
    if (!c || jack_get_sample_rate(c) != 48000 || jack_get_buffer_size(c) != quantum) return 1;
    port = jack_port_register(c, "signal", JACK_DEFAULT_AUDIO_TYPE, JackPortIsOutput, 0);
    if (!port || jack_set_process_callback(c, process, NULL) || jack_set_xrun_callback(c, xrun, NULL) || jack_activate(c)) return 2;
    puts(jack_port_name(port));
    fflush(stdout);
    while (getchar() != EOF) {
        if (atomic_load(&changed_quantum)) {
            fprintf(stderr, "Dry source quantum changed to %u\n", atomic_load(&changed_quantum));
            jack_client_close(c);
            return 3;
        }
        printf("%u %u\n", atomic_load(&xruns), atomic_load(&frames));
        fflush(stdout);
    }
    jack_client_close(c);
    return 0;
}
