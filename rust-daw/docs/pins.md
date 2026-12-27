# Plugin pin mapping in Rust, ported directly from Ardour 9.8

**English** · [Русский](pins.ru.md) <!-- languages -->

**Status as of December 17, 2026.** The [Rust module](../crates/core/src/pins.rs) models how plugin pins map to host buffers. It can assign inputs for multiple instances of the same effect, including a shared sidechain. Integration with the audio graph and graphical editor is still pending. On its own, this code does not run plugins or change how a project sounds.

## Using one voice signal to control two stereo pairs

Consider a four-channel bus carrying two stereo pairs, one for music and one for ambience. Each pair needs its own instance of a stereo compressor. Both detectors should receive the same mono dialogue signal. The host has five input buffers, numbered from zero.

| Buffer | Signal | Destination |
|---|---|---|
| 0 and 1 | Music L/R | Main inputs of the first instance |
| 2 and 3 | Ambience L/R | Main inputs of the second instance |
| 4 | Voice from the dialogue bus | Both detectors |

Suppose the plugin declares its inputs in the order L, detector, R. Assuming the last pin is the sidechain would feed the right channel to the detector. The code therefore takes each input’s explicit role from the plugin description.

| Instance | Local pins | Global pin numbers | Buffers read | Output buffers |
|---|---|---|---|---|
| First | 0, 1, 2 | 0, 1, 2 | 0, 4, 1 | 0, 1 |
| Second | 0, 1, 2 | 3, 4, 5 | 2, 4, 3 | 2, 3 |

Both instances read the voice signal without mixing it into their stereo outputs. The host will still need to send the voice to buffer 4, select the external sidechain on both compressors and keep the voice routed directly to the master bus. This example only assigns existing buffers and assumes the plugin supports the input order shown.

```rust
use daw_lab_core::pins::{
    ChanCount, ChanMapping, DataType::Audio, InputRole::{Main, Sidechain},
    assign_inputs, combine_instances,
};

let mut inputs = vec![ChanMapping::default(); 2];
assign_inputs(&mut inputs, Audio, &[Main, Sidechain, Main], 4, 1).unwrap();
let all_in = combine_instances(&inputs, ChanCount { audio: 3, midi: 0 }).unwrap();
assert_eq!(all_in.sources(Audio, 4).collect::<Vec<_>>(), [1, 4]);
assert_eq!(all_in.lookup_src(Audio, 4), Some(1));

let stereo = ChanCount { audio: 2, midi: 0 };
let mut outputs = vec![ChanMapping::identity(stereo); 2];
outputs[1].offset_to(Audio, 2);
let all_out = combine_instances(&outputs, stereo).unwrap();
assert!(all_out.is_identity(ChanCount::default()));
assert_eq!(all_out.n_total(), 4);
assert_eq!(all_out.lookup_src(Audio, 4), None);
```

The maps describe connections. Linking compressor settings across instances is a separate task for the host. If the session already has separate stereo buses, the same dialogue signal can feed two different inserts. In that case, each insert has its own buffer numbering.

## Mapping rules inherited from Ardour

The port uses specific methods from three GPL-2.0-or-later files in [Ardour 9.8, commit 22ed8656](https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b). The Rust source retains the original copyright notices and records the date and details of the adaptation. The project includes unmodified copies of [chan_mapping.h](../upstream/ardour-source/libs/ardour/ardour/chan_mapping.h), [chan_mapping.cc](../upstream/ardour-source/libs/ardour/chan_mapping.cc) and [plugin_insert.cc](../upstream/ardour-source/libs/ardour/plugin_insert.cc).

1. **Each key combines a data type and a pin number.** The [public ChanMapping interface](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/ardour/chan_mapping.h#L35-L104) associates one value with each key. In plugin input and output maps, the key identifies a pin and the value is a buffer number. Inputs and outputs have separate maps, and [each instance has its own maps](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/ardour/plugin_insert.h#L96-L120). Audio pin 0 and MIDI pin 0 can point to different buffers. The Rust type excludes NIL by construction.
2. **The first assignment wins.** The C++ [set method](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/chan_mapping.cc#L123-L143) inserts into an ordered map. Inserting a key that already exists leaves the mapping unchanged. To reassign a pin in an editor, group `unset` followed by `set` into one undoable operation. Two inputs reading the same buffer have different keys.
3. **Lookups work in both directions.** When no entry matches, [get and get_src](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/chan_mapping.cc#L86-L119) return −1 as an unsigned integer, or `INVALID = u32::MAX`. To convey the information in the original `valid` flag, Rust’s `lookup` and `lookup_src` return `Option<u32>`. An explicitly stored `Some(u32::MAX)` is distinct from `None`. Reverse lookup returns the lowest matching pin number, even if that pin was added later. The Rust port adds a `sources` iterator to expose every matching pin.
4. **Offsets and counts.** [offset_from and offset_to](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/chan_mapping.cc#L145-L169) affect only the selected data type. The low-level implementation preserves wrapping unsigned 32-bit arithmetic. Check each buffer index separately before use. [count and n_total](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/chan_mapping.cc#L237-L258) count assignments, including multiple reads from the same buffer.
5. **Structural checks.** [is_subset, is_identity and is_monotonic](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/chan_mapping.cc#L188-L235) preserve the original conditions. An empty map or one with gaps can pass the identity check. In Ardour 9.8, the monotonicity check rejects entries whose buffer number exceeds the pin number and adjacent entries with equal values. For example, mapping pins 2, 3, 4 to buffers 1, 0, 1 passes. This check alone cannot establish that it is safe to overwrite an input buffer. [PluginInsert performs additional checks](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/plugin_insert.cc#L1742-L1775).
6. **Inputs and detectors.** The port implements the standard branch of [PluginInsert::reset_map](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/plugin_insert.cc#L1883-L1932) without Split. For each supplied instance, `assign_inputs` replaces the map for the selected data type. When several external buffers are available, the function assigns detectors to them in round-robin order, continuing across instance boundaries. With no external buffers, the corresponding pins remain unconnected.
7. **Combined map.** The formula from [input_map and output_map](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/plugin_insert.cc#L1595-L1655) is `local pin + instance index × number of pins of this type per instance`. The count includes unconnected pins. A missing pin leaves a gap in the combined numbering. The Rust port checks for overflow and for pins outside the instance’s range. The caller still has to validate buffer indices.

## Limits and verification

The model uses a `BTreeMap` internally, so updates may allocate memory. It is intended for the control thread. Before processing audio, the host will need to prepare immutable index arrays, verify that buffers exist, check for simultaneous writes to the same output and feedback loops, compensate for latency and pass the completed routing plan to the engine at a block boundary. The port does not yet include [Ardour’s map validation and cleanup](https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/plugin_insert.cc#L1778-L1869), automatic selection of the instance count, Split, MIDI bypass, pass-through routing, XML parsing or the user interface.

To run the eight built-in tests from the DAW Lab root directory, use a Rust compiler that supports the 2024 edition.

```sh
test_dir="$(mktemp -d)"
rustc --edition 2024 --test crates/core/src/pins.rs -o "$test_dir/pins"
"$test_dir/pins"
```

All eight tests passed. We also ran a one-time comparison against C++ on Linux. We compiled the original methods from lines 30–52, 71–170 and 188–262 of `chan_mapping.cc` separately with the actual Ardour header. For each of five audio pins, we tried six states — unmapped, buffer 0, 1, 2, 3 or `u32::MAX`. For each mapped pin, we tried inserting a different value under the same key. MIDI pin 0 stayed mapped to buffer 9. For each of the 7,776 maps, we also tested a copy after removing audio pin 3, offsetting the keys by −1 and the values by +1. We compared forward and reverse lookups, including whether a match existed, as well as counts, subset membership, identity and monotonicity. All 15,552 rows of C++ and Rust output matched byte for byte. Rust tests covered the instance and detector logic. We did not build the full PluginInsert for this comparison.
