// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <lv2/core/lv2.h>
#include <stdint.h>

#define D6_ACE_OFFLINE_URI "urn:dawlab:ace-isolated-stereo#offline-v1"

enum D6_OfflineReason {
	D6_OK, D6_STARTING, D6_DISCONNECTED, D6_TIMEOUT, D6_BAD_REPLY,
	D6_START_FAILED, D6_QUEUE_FULL, D6_PRIOR_DRY
};

// One instance and one render. Block numbers start at 1 and include
// failed submissions. Frames start at 0 in freewheel input order (including
// preroll). packet is the transport sequence, 0 if no packet was observed.
typedef struct {
	uint64_t blocks, frames, confirmed, confirmed_frames;
	uint64_t first_block, first_frame, packet;
	uint32_t first_size, reason;
} D6_OfflineReport;

// Call on the run thread between calls or with processing suspended.
// Reset only before a new export. Restart and activate preserve failures.
typedef struct {
	void (*reset) (LV2_Handle);
	void (*read) (LV2_Handle, D6_OfflineReport*);
} D6_OfflineInterface;
