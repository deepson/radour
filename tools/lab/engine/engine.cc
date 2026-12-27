// SPDX-License-Identifier: GPL-3.0-or-later
// One local client, one copy, one owner. No command handler runs in the audio callback.
#include <algorithm>
#include <array>
#include <cerrno>
#include <chrono>
#include <cmath>
#include <csignal>
#include <filesystem>
#include <string_view>
#include <sstream>
#include <libxml/xmlreader.h>
#include "midi++/midnam_patch.h"
#include <fstream>
#include <functional>
#include <iostream>
#include "ardour/auditioner.h"
#include <limits>
#include <memory>
#include <map>
#include <set>
#include <thread>
#include <vector>
#include <fcntl.h>
#include <poll.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>
#include <nlohmann/json.hpp>

#include "pbd/abstract_ui.h"
#include "pbd/abstract_ui.inc.cc"
#include "pbd/xml++.h"
#include <fftw3.h>
#include <zlib.h>
#include "ardour/audioplaylist.h"
#include "ardour/ardour.h"
#include "ardour/audio_track.h"
#include "ardour/capture_preview.h"
#include "ardour/disk_writer.h"
#include "ardour/audio_backend.h"
#include "ardour/offline_clock.h"
#include "ardour/audio_port.h"
#include "ardour/runtime_functions.h"
#include "ardour/port_set.h"
#include "ardour/port_insert.h"
#include "ardour/io_plug.h"
#include "ardour/mtdm.h"
#include "ardour/audiofilesource.h"
#include "ardour/audioregion.h"
#include "ardour/silentfilesource.h"
#include "ardour/strip_silence.h"
#include "ardour/transient_detector.h"
#include "ardour/onset_detector.h"
#include "ardour/region_fx_plugin.h"
#include "ardour/reverse.h"
#include "ardour/rb_effect.h"
#include "ardour/stretch.h"
#include <rubberband/RubberBandStretcher.h>
#include "ardour/interthread_info.h"
#include "ardour/dB.h"
#include "pbd/progress.h"
#include "ardour/import_status.h"
#include "ardour/location.h"
#include "ardour/playlist.h"
#include "ardour/session_playlists.h"
#include "ardour/region_factory.h"
#include "ardour/audioengine.h"
#include "ardour/meter.h"
#include "ardour/mixer_scene.h"
#include "ardour/delivery.h"
#include "ardour/dsp_filter.h"
#include "ardour/plugin_insert.h"
#include "ardour/audio_buffer.h"
#include "ardour/buffer_set.h"
#include "ardour/process_thread.h"
#include "ardour/lv2_plugin.h"
#include "ardour/async_midi_port.h"
#include "ardour/midi_buffer.h"
#include "ardour/midi_model.h"
#include "ardour/quantize.h"
#include "ardour/midi_region.h"
#include "ardour/midi_source.h"
#include "ardour/midi_track.h"
#include "ardour/midi_scene_change.h"
#include "ardour/smf_source.h"
#include "ardour/triggerbox.h"
#include "ardour/route_group.h"
#include "ardour/vca.h"
#include "ardour/vca_manager.h"
#include "ardour/monitor_control.h"
#include "ardour/analysis_graph.h"
#include "ardour/export_handler.h"
#include "ardour/export_status.h"
#include "ardour/export_timespan.h"
#include "ardour/export_channel_configuration.h"
#include "ardour/export_format_specification.h"
#include "ardour/export_filename.h"
#include "ardour/broadcast_info.h"
#include "ardour/mute_control.h"
#include "ardour/solo_control.h"
#include "ardour/solo_isolate_control.h"
#include "ardour/solo_safe_control.h"
#include "ardour/phase_control.h"
#include "ardour/panner_shell.h"
#include "ardour/pannable.h"
#include "ardour/amp.h"
#include "ardour/send.h"
#include "ardour/internal_send.h"
#include "ardour/plugin_manager.h"
#ifdef VST3_SUPPORT
#include "ardour/vst3_scan.h"
#ifdef LXVST_SUPPORT
#include "ardour/vst2_scan.h"
#include "ardour/lxvst_plugin.h"
#include "ardour/vst_types.h"
#include "ardour/vestige/vestige.h"
#endif
#include "vst3_display.h"
#endif
#include "ardour/rc_configuration.h"
#include "ardour/revision.h"
#include "ardour/session.h"
#include "ardour/subtitle_command.h"
#include "ardour/automation_watch.h"
#include "ardour/butler.h"
#include "../../../gtk2_ardour/dub_gain.h"
#include "../../../libs/ardour/session_key_state.h"

#include "dawlab_kit.h"
namespace fs = std::filesystem;
using namespace ARDOUR;
using namespace std::chrono_literals;
using Json = nlohmann::json;

#include "selection_meter.h"
#include "rta_meter.h"
#include "selection_fft.h"

namespace {

struct Rejected {
	const char* code;
};

void require (bool ok, const char* code = "invalid") {
	if (!ok) {
		throw Rejected {code};
	}
}

struct Request : BaseUI::BaseRequestObject {};

class Owner : public AbstractUI<Request> {
public:
	Owner () : AbstractUI<Request> ("lab-engine") {
		_run_loop_thread = PBD::Thread::self ();
		set_event_loop_for_thread (this);
		SessionEvent::create_per_thread_pool ("lab-engine", 512);
		attach_request_source ();
	}

	void do_request (Request* r) override {
		if (r->type == CallSlot) {
			r->the_slot ();
		}
	}

	sigc::connection piano_timeout (sigc::slot<bool> const& tick) {
		return m_context->signal_timeout ().connect (tick,10);
	}

	void pump () {
		for (int n = 0; n < 16 && m_context->iteration (false); ++n) {}
	}

	template<typename Predicate>
	void await (Predicate ready, const char* message = "transport timeout") {
		auto deadline = std::chrono::steady_clock::now () + 3s;
		do {
			pump ();
			if (ready ()) {
				return;
			}
			std::this_thread::sleep_for (2ms);
		} while (std::chrono::steady_clock::now () < deadline);
		// A queued request may still execute. Do not accept another command.
		throw std::runtime_error (message);
	}
};

#include <atomic>
#include "effects.inc.h"
#include "native_ace.inc.h"

static std::atomic<bool> windows_changed {false};
static void pump_windows ();
static void close_windows ();
static bool editor_active (std::string const&);
static void show_windows (std::shared_ptr<PluginInsert> const&,std::string const&,bool,float);

// Developer hosts use the matching Waf tree. The installed host has no
// checkout fallback, even if an old build happens to exist on this system.
static fs::path engine_resources ()
{
#ifdef LAB_TREE
	return fs::path (LAB_TREE);
#else
	auto base = fs::canonical ("/proc/self/exe").parent_path () / "ardour";
	require (fs::is_regular_file (base / "system_config") && base.string ().find (':') == std::string::npos, "runtime_directory");
	return base;
#endif
}

struct Profile {
	std::string dir;
	Profile (bool live) {
		const auto root = engine_resources ();
		const auto libs = root / "build/libs";
		std::string runtime = live && getenv ("XDG_RUNTIME_DIR") ? getenv ("XDG_RUNTIME_DIR") : "";
		capture_windows_env (live);
		capture_native_env ();
		std::map<std::string,std::string> screen;
		if (!wine_data.empty ()) for (auto name : {"DISPLAY","XAUTHORITY"})
			if (auto value=getenv (name)) screen[name]=value;
		char pattern[] = "/tmp/dawlab-engine-XXXXXX";
		require (mkdtemp (pattern), "profile");
		dir = pattern;
		require (!clearenv (), "profile");
		for (auto const& x:screen) setenv (x.first.c_str (),x.second.c_str (),1);
		for (auto key : {"HOME", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_RUNTIME_DIR",
		                 "XDG_STATE_HOME", "TMPDIR", "ARDOUR_DLL_PATH", "LADSPA_PATH",
		                 "VST_PATH", "LXVST_PATH", "VST3_PATH"}) {
			require (!setenv (key, dir.c_str (), 1), "profile");
		}
		require (!chdir (dir.c_str ()), "profile");
		// Only expose Ardour's own EBU R128 and dBTP analyzers to Vamp.
		fs::create_directory (dir + "/vamp");
		fs::create_symlink (libs / "vamp-plugins/libardourvampplugins.so", dir + "/vamp/libardourvampplugins.so");
		require (!setenv ("VAMP_PATH", (dir + "/vamp").c_str (), 1), "profile");
		fs::create_directory (dir + "/lv2");
		setenv ("LV2_PATH", (dir + "/lv2").c_str (), 1);
		setenv ("PATH", "/usr/bin:/bin", 1);
		setenv ("LC_ALL", "C", 1);
		setenv ("ARDOUR_NO_PATCHFILES", "1", 1);
		const auto extra = ":" + (root / "build").string () + ":" + (root / "build/gtk2_ardour").string ();
		setenv ("ARDOUR_CONFIG_PATH", (root.string () + extra).c_str (), 1);
		setenv ("ARDOUR_DATA_PATH", ((root / "share").string () + extra).c_str (), 1);
		setenv ("ARDOUR_BACKEND_PATH", (libs / "backends/dummy").c_str (), 1);
		if (live) {
			require (fs::path (runtime).is_absolute () && fs::is_directory (runtime), "runtime_dir");
			setenv ("XDG_RUNTIME_DIR", runtime.c_str (), 1);
			setenv ("JACK_NO_START_SERVER", "1", 1);
			// PipeWire defaults to 768 ports, reached at ~188 stereo tracks.
			// Scope this setting to the host's throwaway JACK client profile.
			fs::create_directories (dir + "/pipewire/jack.conf.d");
			std::ofstream out (dir + "/pipewire/jack.conf.d/90-daw-lab.conf");
			out << "jack.properties = { jack.max-client-ports = 2048 jack.locked-process = false }\n";
			out.close ();
			require (out.good (), "profile");
			setenv ("ARDOUR_BACKEND_PATH", (libs / "backends/jack").c_str (), 1);
		}
		setenv ("ARDOUR_PANNER_PATH", (libs / "panners").c_str (), 1);
	}
	~Profile () {
		std::error_code ec;
		fs::remove_all (dir, ec);
	}
};

struct Lock {
	int fd;
	explicit Lock (fs::path const& dir) : fd (open (dir.c_str (), O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)) {
		require (fd >= 0, "copy_required");
		if (flock (fd, LOCK_EX | LOCK_NB)) {
			close (fd);
			throw Rejected {"busy"};
		}
	}
	~Lock () { close (fd); }
};

std::string attr (XMLNode const& node, const char* key) {
	std::string value;
	node.get_property (key, value);
	return value;
}

#include "soundfont.inc.h"

// Admit self-contained test sessions only. This is a compatibility check, not a sandbox for untrusted XML.
using ExpectedRegionFx = std::map<std::string,std::vector<std::pair<std::string,std::string>>>;

// Session::unknown_processors checks mixer processors only. Region::set_state
// may skip an unavailable processor, so verify each saved chain independently.
void verify_region_fx (ExpectedRegionFx const& expected) {
	if (expected.empty ()) return;
	std::size_t count = 0;
	for (auto const& item : RegionFactory::all_regions ()) {
		auto chain = expected.find (item.first.to_s ());
		if (chain == expected.end ()) continue;
		auto region = item.second;
		require (region && region->n_region_fx () == chain->second.size (), "missing_plugin");
		for (std::size_t i = 0; i < chain->second.size (); ++i) {
			auto fx = region->nth_plugin (i);
			auto const& id = chain->second[i];
			require (fx && fx->plugin () && fx->id ().to_s () == id.first &&
			         fx->plugin ()->unique_id () == id.second, "missing_plugin");
		}
		++count;
	}
	require (count == expected.size (), "missing_plugin");
}

struct PluginRequirements {
	std::set<std::string> vst;
	bool ace_reverb = false;
};

void inspect (XMLNode const& node, fs::path const& media, bool native, unsigned& plugins, ExpectedRegionFx& expected, PluginRequirements& required, bool in_insert = false) {
	auto const& tag = node.name ();
	if (tag == "Session") {
		// Session::state preserves opaque Extra XML, but would discard unknown siblings.
		static const std::set<std::string> known {
			"ProgramVersion", "EngineHints", "EngineState", "MIDIPorts", "Config", "Metadata",
			"Sources", "TriggerBindings", "Regions", "CompoundAssociations", "Selection", "Locations",
			"Bundles", "VCAManager", "Routes", "Playlists", "UnusedPlaylists", "RouteGroups",
			"Speakers", "TempoMap", "ControlProtocols", "Extra", "Script", "MixerScenes", "IOPlugins"
		};
		std::set<std::string> seen;
		for (auto child : node.children ()) {
			require (known.count (child->name ()) && seen.insert (child->name ()).second, "unsupported_state");
		}
	} else if (tag == "Extra") {
		return;
	} else if (tag == "freeze-info") {
		require (native && attr (node,"state")=="Frozen" && !attr (node,"playlist-id").empty () &&
		         !node.children ().empty (),"unsupported_state");
		std::set<std::string> ids;
		for (auto* saved : node.children ()) {
			auto id=attr (*saved,"id");
			require (saved->name ()=="processor" && !id.empty () && ids.insert (id).second &&
			         saved->children ().size ()==1 && saved->children ().front ()->name ()=="Processor" &&
			         attr (*saved->children ().front (),"id")==id,"unsupported_state");
		}
	} else if (tag == "Processor") {
		// In plugin-safe mode Route::unknown_processors() deliberately returns an empty list.
		// Do not silently play or save a route with ignored or bypassed inserts.
		static const std::set<std::string> builtin {
			"amp", "trim", "meter", "main-volume", "polarity", "main-outs", "delay", "monitor",
			"monreturn", "intreturn", "diskreader", "diskwriter", "triggerbox", "intsend", "send"
		};
		// Native sidechains serialize as a processor nested inside the
		// admitted insert. Keep checking its ports recursively.
		if (attr (node,"type")=="sidechain") {
			require (native && in_insert,"unsupported_processor");
		} else if (attr (node,"type")=="port") {
			// Native PortInsert only. Its IO is inspected recursively
			// and all ExtConnection entries are detached before use.
			require (native && !in_insert,"unsupported_processor");
		} else if (!builtin.count (attr (node, "type"))) {
			auto uri = attr (node,"unique-id");
			auto type = attr (node,"type");
			if (native && (type=="vst3" || type=="lxvst")) {
				require ((type=="vst3" && studio_vst (uri)) || windows_class (uri,type),"missing_vst");
				required.vst.insert (uri);
			} else {
				if (uri == "urn:ardour:a-reverb") required.ace_reverb = true;
				if (uri == fluid_uri) check_sf2_state (node, media.parent_path ().parent_path ());
				require (native && type=="lv2" && (admitted_insert (uri) || (uri==fluid_uri && has_fluid ()) ||
				         uri == "https://community.ardour.org/node/7596" || uri == "urn:dawlab:octet"), "unsupported_processor");
			}
			++plugins;
		}
	} else if (native && tag == "Connection") {
		require (attr (node, "other").find (':') == std::string::npos, "external_connection");
	} else if (tag == "RegionFXPlugin") {
		uint32_t count = 0;
		require (native && attr (node,"type") == "lv2" && admitted_insert (attr (node,"unique-id"))
		         && node.get_property ("count",count) && count>0 && count<=32, "unsupported_plugin");
		++plugins;
	} else if (tag == "IOPlugins" && !node.children ().empty ()) {
		// Native LV2 IOPlug is distinct from a strip insert. Never load an
		// arbitrary module from this branch of an imported session.
		require (native && node.children ().size ()<=32,"unsupported_plugin");
		for (auto io:node.children ()) {
			require (io->name ()=="IOPlug" && attr (*io,"type")=="lv2" &&
			         attr (*io,"unique-id")=="urn:ardour:a-eq","unsupported_plugin");
			++plugins;
		}
	} else if (tag == "Option") {
		auto key = attr (node, "name");
		auto value = attr (node, "value");
		if (key == "raid-path" || key == "audio-search-path" || key == "midi-search-path") {
			require (value.empty (), "external_media");
		} else if (key == "external-sync") {
			require (value == "0", "external_sync");
		}
	} else if (tag == "Source") {
		fs::path name = attr (node, "name");
		require (!name.empty () && name == name.filename () && name != "." && name != "..", "external_media");
		require (attr (node, "type") == "audio" || attr (node, "type") == "midi", "unsupported_source");
		auto folder = attr (node, "type") == "audio" ? "audiofiles" : "midifiles";
		require (fs::is_regular_file (media / folder / name), "missing_media");
	} else if (tag == "Script") {
		// Ardour 9.8 writes "scripts = {} " even for an empty session.
		require (node.children ().size () == 1 && node.child_content () == "c2NyaXB0cyA9IHt9IA==", "session_script");
	} else if (tag == "Protocol") {
		require (attr (node, "active") == "0" && node.children ().empty (), "control_surface");
	} else if (tag == "Controllable" && attr (node, "name") == "rec-enable") {
		require (attr (node, "value") == "0", "record_armed");
	} else if (tag == "AutomationList") {
		auto state = attr (node, "state");
		require (state.empty () || state == "Off" || state == "Play", "automation_write");
	}
	for (auto child : node.children ()) {
		if (child->name () == "RegionFXPlugin") {
			require (tag == "Region" && !attr (node,"id").empty () && !attr (*child,"id").empty (), "unsupported_plugin");
			auto& slots = expected[attr (node,"id")];
			auto slot = attr (*child,"id");
			require (slots.size () < 16 && std::none_of (slots.begin (), slots.end (),
			         [&] (auto const& p) {return p.first == slot;}), "unsupported_plugin");
			slots.emplace_back (slot,attr (*child,"unique-id"));
		}
		inspect (*child, media, native, plugins, expected, required, tag=="Processor" && (attr (node,"type")=="lv2" || attr (node,"type")=="vst3" || attr (node,"type")=="lxvst"));
	}
}

#include "port_hints.inc.h"

// Do not reconnect a microphone or external client on session open. Internal
// connections remain intact. This runs only on the explicit working copy.
void detach_hardware (XMLNode& node, bool io = false) {
	if (node.name () == "Extra") return;
	if (node.name () == "Port") {
		node.remove_nodes_and_delete ("ExtConnection");
		// With no entry for the current backend Ardour auto-connects
		// standard buses. The preconfigured Unit-Test Dummy uses the
		// JACK backend ID too. Its simulated hardware latency changes
		// pre-roll blocks and therefore MIDI instrument output. An empty
		// entry means deliberately disconnected (Port::has_ext_connection).
		if (io) node.add_child ("ExtConnection")->set_property ("for", "JACK");
	}
	for (auto child : node.children ()) detach_hardware (*child,node.name ()=="IO");
}

float check_copy (fs::path const& file, bool live, bool verify, bool render_copy, unsigned& io_count, unsigned& plugins, ExpectedRegionFx& expected, PluginRequirements& required) {
	auto dir = file.parent_path ();
	require (fs::is_regular_file (dir / ".dawlab-copy-v1"), "copy_required");
	std::string marker;
	std::getline (std::ifstream (dir / ".dawlab-copy-v1"), marker);
	require (file.is_absolute () && file.extension () == ".ardour" && marker == file.filename () &&
	         fs::is_regular_file (file), "copy_required");
	// Session::load_state also accepts a bare file with the snapshot name.
	// A second file would bypass validation of the .ardour state.
	require (!fs::is_regular_file (dir / file.stem ()) && file.string ().find_first_of (":\\") == std::string::npos,
	         "ambiguous_path");
	fs::path media;
	for (auto const& entry : fs::recursive_directory_iterator (dir)) {
		if (entry.path ().parent_path () == dir / "interchange" && entry.is_directory () &&
		    entry.path ().filename ().string ().front () != '.') {
			require (media.empty (), "ambiguous_path");
			media = entry.path ();
		}
		require (!entry.is_symlink () && (entry.is_directory () ||
		         (entry.is_regular_file () && entry.hard_link_count () == 1)), "linked_file");
		auto ext = entry.path ().extension ();
		require (ext != ".pending" && ext != ".reclog", "recovery_required");
	}
	XMLTree tree;
	require (tree.read (file) && tree.root () && tree.root ()->name () == "Session" &&
	         attr (*tree.root (), "version") == std::to_string (CURRENT_SESSION_FILE_VERSION), "session_format");
	require (!media.empty () && !fs::exists (dir / "sounds"), "unsupported_media_layout");
	require (!fs::exists (dir / ".dawlab-recording.json"), "recovery_required");
	inspect (*tree.root (), media, live || verify, plugins, expected, required);
	if (auto io=tree.root ()->child ("IOPlugins")) io_count=io->children ().size ();
	if (live || render_copy) {
		if (live) remember_ports (*tree.root ());
		detach_hardware (*tree.root ());
		auto tmp = file.string () + ".detached";
		require (!fs::exists (tmp) && tree.write (tmp), "prepare_failed");
		fs::rename (tmp, file);
	}
	float rate;
	SampleFormat fmt;
	std::string version;
	require (!Session::get_info_from_path (file, rate, fmt, version) && rate > 0, "session_format");
	return rate;
}

struct Runtime {
	AudioEngine* engine;
	Runtime () {
		// GPUI owns discovery. The default headless init_post_engine()
		// would perform a second, unrestricted PluginManager refresh.
		require (ARDOUR::init (true, "", true), "init");
		Temporal::reset ();
		Config->set_processor_usage (1);
		Config->set_stop_at_session_end (true);
		Config->set_use_master_volume (true);
		Config->set_io_thread_count (1);
		Config->set_save_history (true);
		Config->set_saved_history_depth (std::numeric_limits<int32_t>::max ());
		Session::set_disable_all_loaded_plugins (true);
		engine = AudioEngine::instance ();
	}
	~Runtime () {
		if (engine && engine->running ()) {
			engine->stop ();
		}
		ARDOUR::cleanup ();
	}
};

// Directory flock coordinates our hosts. Also catch an external editor's
// rename or in-place write before save_state replaces the snapshot.
class SnapshotFile {
	fs::path file;
	struct stat original;
	fs::path history;
	bool restored = false;
	struct stat loaded_history {};
	// A named save gets its own on-disk UUID. libardour restores the
	// previous in-memory UUID on return from Session::save_state().
	std::string saved_uuid;

	struct stat stamp () const {
		struct stat st;
		require (!lstat (file.c_str (), &st) && S_ISREG (st.st_mode) && st.st_nlink == 1, "changed_on_disk");
		return st;
	}

	struct stat history_stamp () const {
		struct stat st;
		require (!lstat (history.c_str (), &st) && S_ISREG (st.st_mode) && st.st_nlink == 1, "unsupported_history");
		return st;
	}

	static bool unchanged (struct stat const& a, struct stat const& b) {
		return a.st_dev == b.st_dev && a.st_ino == b.st_ino && a.st_size == b.st_size &&
		       a.st_ctim.tv_sec == b.st_ctim.tv_sec && a.st_ctim.tv_nsec == b.st_ctim.tv_nsec;
	}

	// SequenceProperty::clone_from_xml inserts region references into two
	// std::sets of shared_ptrs. Their iteration order depends on this process's
	// addresses, not on the XML. Compare only these sets by ID. Keep the order
	// of transactions, commands, groups and the Add/Remove boundary intact.
	static bool order_midi_ids (XMLNode& root) {
		if (root.name () != "UndoHistory") return false;
		for (auto tx : root.children ("UndoTransaction")) {
			for (auto cmd : tx->children ("StatefulDiffCommand")) {
				if (attr (*cmd, "type-name") != "ARDOUR::MidiPlaylist") continue;
				for (auto changes : cmd->children ("Changes")) {
					for (auto list : changes->children ("Regions")) {
						std::set<std::string> added, removed;
						for (auto row : list->children ()) {
							auto id = row->property ("id");
							if (!id || id->value ().empty () || row->properties ().size () != 1 ||
							    !row->children ().empty ()) return false;
							if (row->name () == "Add") {
								if (!removed.empty () || !added.insert (id->value ()).second) return false;
							} else if (row->name () == "Remove") {
								if (added.count (id->value ()) || !removed.insert (id->value ()).second) return false;
							} else return false;
						}
						auto row = list->children ().begin ();
						for (auto const& id : added) (*row++)->property ("id")->set_value (id);
						for (auto const& id : removed) (*row++)->property ("id")->set_value (id);
					}
				}
			}
		}
		return true;
	}

	static bool same_history (XMLNode& disk, XMLNode const& expected) {
		if (disk == expected) return true;
		// Never change the native snapshot used for strict post-save verification.
		XMLNode copy (expected);
		return order_midi_ids (disk) && order_midi_ids (copy) && disk == copy;
	}
public:
	fs::path const& path () const { return file; }
	std::string uuid (Session const& session) const { return saved_uuid.empty () ? session.uuid () : saved_uuid; }
	explicit SnapshotFile (fs::path const& path) : file (path), original (stamp ()), history (path) {
		history.replace_extension (".history");
	}

	void restore (Session& session) {
		require (session.snap_name () == file.stem (), "ambiguous_path");
		if (fs::exists (history)) {
			// A headless Session does not restore GTK's history automatically.
			// save_state would otherwise rotate the .history away even on a fader-only edit.
			loaded_history = history_stamp ();
			require (session.restore_history ("") == 0, "unsupported_history");
			restored = true;
		}
	}

	std::unique_ptr<XMLNode> validate (Session& session, bool capture = false) {
		check_banks (session);
		require (session.snap_name () == file.stem (), "changed_on_disk");
		require (unchanged (stamp (), original), "changed_on_disk");
		for (auto ext : {".pending", ".reclog", ".tmp"}) {
			if (capture && std::string (ext) != ".tmp") continue;
			auto path = file;
			require (!fs::exists (path.replace_extension (ext)), "recovery_required");
		}
		// Refuse a lossy restore (e.g. commands only registered by the GUI).
		require (restored == fs::exists (history), "changed_on_disk");
		std::unique_ptr<XMLNode> expected;
		if (restored) require (unchanged (history_stamp (), loaded_history), "unsupported_history");
		if (capture && session.undo_depth ()) {
			expected.reset (&session.history ().get_state (-1));
		} else if (restored) {
			XMLTree before;
			expected.reset (&session.history ().get_state (-1));
			require (session.undo_depth () && before.read (history) && before.root () &&
			         same_history (*before.root (), *expected), "unsupported_history");
		}
		return expected;
	}

	// SES-02. Keep and switch use Ardour's own source and MIDI fork
	// semantics. Only a new sibling of our locked working file is legal.
	void branch (Session& session, std::string const& name, bool activate) {
		require (!name.empty () && name.size () <= 160 && name.front () != '.' && name.front () != ' ' &&
		         name.back () != '.' && name.back () != ' ' && name.find_first_of ("<>:\"/\\|?*") == std::string::npos &&
		         std::none_of (name.begin (),name.end (),[] (unsigned char c) { return c < 32 || c == 127; }) &&
		         fs::path (name).extension () != ".ardour", "invalid_name");
		auto const root = file.parent_path ();
		for (auto suffix : {"", ".ardour", ".history", ".tmp", ".pending", ".reclog", ".ardour.bak", ".history.bak", ".ardour.detached", ".gpui-tracks.json"}) {
			struct stat st;
			require (::lstat ((root / (name + suffix)).c_str (), &st) < 0 && errno == ENOENT, "snapshot_exists");
		}
		auto expected = validate (session);
		auto const next = root / (name + ".ardour");
		auto const marker = root / ".dawlab-copy-v1";
		std::string current;
		std::getline (std::ifstream (marker),current);
		require (current == file.filename (), "copy_required");
		if (session.save_state (name,false,activate) != 0) {
			if (session.snap_name () != file.stem ()) throw std::runtime_error ("cannot activate incomplete snapshot");
			throw Rejected {"save_failed"};
		}
		XMLTree tree;
		if (!tree.read (next) || !tree.root () || tree.root ()->name () != "Session")
			throw std::runtime_error ("snapshot readback failed");
		SnapshotFile candidate (next);
		candidate.saved_uuid = attr (*tree.root (),"uuid");
		candidate.restored = fs::is_regular_file (candidate.history);
		if (candidate.restored) candidate.loaded_history = candidate.history_stamp ();
		if (expected) {
			XMLTree after;
			if (!after.read (candidate.history) || !after.root () || !(*after.root () == *expected))
				throw std::runtime_error ("snapshot history unconfirmed");
		}
		if (!activate) return;
		if (session.snap_name () != name || candidate.saved_uuid.empty ())
			throw std::runtime_error ("snapshot activation unconfirmed");
		auto tmp = (root / ".dawlab-switch-XXXXXX").string ();
		int fd = ::mkstemp (tmp.data ());
		if (fd < 0) throw std::runtime_error ("snapshot marker could not be staged");
		auto const label = next.filename ().string ();
		bool ready = ::write (fd,label.data (),label.size ()) == static_cast<ssize_t> (label.size ()) && !::fsync (fd);
		if (::close (fd) || !ready || ::rename (tmp.c_str (),marker.c_str ())) {
			::unlink (tmp.c_str ());
			throw std::runtime_error ("snapshot marker could not be published");
		}
		*this = std::move (candidate);
	}

	void save (Session& session, bool capture = false) {
		auto expected = validate (session, capture);
		require ((capture ? session.save_capture_state () : session.save_state ("")) == 0 && !session.dirty (), "save_failed");
		original = stamp ();
		saved_uuid.clear ();
		if (expected) {
			restored = true;
			loaded_history = history_stamp ();
			XMLTree after;
			// save_state does not propagate a save_history I/O error.
			if (!after.read (history) || !after.root () || !(*after.root () == *expected)) {
				throw std::runtime_error ("snapshot written, history unconfirmed");
			}
		}
	}
};

class Surface {
	Session& session;
	Owner& owner;
	SnapshotFile& file;
	std::shared_ptr<RouteList> tracks;
	struct Change {
		std::function<void (double)> apply;
		double before, after;
		// Only changes whose apply() rechecks graph_editable() and
		// leaves the processor list and port counts intact may opt in.
		bool live_wiring = false;
	};
	std::vector<Change> history;
	size_t cursor = 0;
	bool imported = false;
	bool follow_regions = true;
	bool live;
	bool verify_mode;
	std::shared_ptr<Track> capture;
	static constexpr char const* midi_take = "@MIDI";
#include "midi_replace.inc.h"
	// REC-02/03. All destinations are validated before touching the first
	// writer. A take is one transport start, one recovery journal, one edit.
	struct TakeLane {
		std::shared_ptr<Track> track;
		std::shared_ptr<Playlist> playlist;
		std::set<std::string> before;
		std::string old_group, new_group;
		std::vector<std::shared_ptr<Region>> layers;
		std::vector<std::string> ports;
		std::shared_ptr<MidiReplacement> replacement;
		std::weak_ptr<DiskWriter> writer;
		MeterPoint meter;
		MonitorChoice monitor;
		bool midi () const { return track->data_type ()==DataType::MIDI; }

		explicit TakeLane (std::shared_ptr<Track> const& t)
			: track (t), playlist (t->playlist ()), old_group (playlist->pgroup_id ()),
			  meter (t->meter_point ()), monitor (t->monitoring_control ()->monitoring_choice ()) {
			auto list=playlist->region_list ();
			for (auto const& r:*list) before.insert (r->id ().to_s ());
		}
		bool wired () const {
			if (midi ()) return track->input ()->connected ();
			if (ports.size ()!=track->n_inputs ().n_audio ()) return false;
			for (size_t i=0;i<ports.size ();++i) {
				auto port=track->input ()->audio (i);
				std::vector<std::string> links;
				port->get_connections (links);
				if (links.size ()!=1 || !port->connected_to (ports[i])) return false;
			}
			return true;
		}
	};
	std::vector<TakeLane> take_lanes;
	std::shared_ptr<MidiTrack> midi_writer;
	bool recording_midi () const {return capture && bool (midi_writer);}
	std::vector<std::shared_ptr<CapturePreview>> traces;
	bool track_take = false;
	bool temporary_input = true;
	std::string source;
	unsigned plugins;
	samplepos_t correction = 0;
	samplepos_t punch = 0;
	bool loop_capture = false;
	samplecnt_t record_lead = 0;
	bool counting = false;
	std::shared_ptr<std::atomic<unsigned>> laps = std::make_shared<std::atomic<unsigned>> (0);
	PBD::ScopedConnection lap_signal;
	// DSP latency changes can arrive *after* the parameter transaction.
	// Signal handlers may be called in the audio thread. Publish no
	// processor references there; inspect the graph on the owner instead.
	std::shared_ptr<std::atomic<bool>> latency_changed = std::make_shared<std::atomic<bool>> (false);
	PBD::ScopedConnection latency_signal;

	// IO-01 / HOST-06 / MEDIA-03. Only specific libardour control-side
	// operations opt into this. Never interrupt capture, export or a locate.
	bool graph_editable () const {
		return requested_scene < 0 && !capture && !armed () && !delivery &&
		       !session.config.get_external_sync () &&
		       (stopped () || (session.transport_rolling () && !session.locate_pending () &&
		                      !session.global_locate_pending ()));
	}

	bool stopped () const {
		return session.transport_stopped () && !session.locate_pending () && !session.global_locate_pending ();
	}

	bool armed () const {
		return session.get_record_enabled () || session.have_rec_enabled_track ();
	}

	Json level (std::shared_ptr<Route> master) const {
		Json peak = nullptr;
		if (master) {
			// foreach_processor holds the route's processor read lock during meter access.
			auto meter = master->peak_meter ();
			master->foreach_processor ([&] (std::weak_ptr<Processor> const& p) {
				if (meter && p.lock () == meter) {
					float db = meter->meter_level (0, MeterMCP);
					if (std::isfinite (db)) {
						peak = db;
					}
				}
			});
		}
		return peak;
	}

	Json transport () const {
		return {{"sample", session.transport_sample ()}, {"tick", Temporal::timepos_t (session.transport_sample ()).beats ().to_ticks ()}, {"xruns", session.get_xrun_count ()}, {"capture_xruns", session.capture_xruns ()}, {"rolling", session.transport_rolling ()},
		        {"adjusting", bool (audition)}, {"analysis", analysis ()}, {"master_peak_db", level (session.master_out ())}, {"input_peak_db", level (capture)},
		        {"stopped", stopped ()}, {"auto_play", session.config.get_auto_play ()},
		        {"record_enabled", armed ()}, {"recording", session.actively_recording ()}};
	}

	bool writable (std::shared_ptr<AutomationControl> const& control) const {
		auto slave = std::dynamic_pointer_cast<SlavableAutomationControl> (control);
		return control && control->writable () && (!slave || !slave->slaved ()) && control->automation_state () == Off;
	}

	Json regions () const {
		Json rows = Json::array ();
		for (auto const& route : *tracks) {
			auto track = std::dynamic_pointer_cast<AudioTrack> (route);
			if (!track || !track->playlist ()) {
				continue;
			}
			auto list = track->playlist ()->region_list ();
			for (auto const& region : *list) {
				auto r = std::dynamic_pointer_cast<AudioRegion> (region);
				if (!r) {
					continue;
				}
				require (rows.size () < 16384, "region_limit");
				Json row = Json::object ();
				row["track_id"] = route->id ().to_s ();
				row["id"] = r->id ().to_s ();
				row["start"] = r->position_sample ();
				row["length"] = r->length_samples ();
				row["offset"] = r->start_sample ();
				row["gain"] = r->scale_amplitude ();
				row["muted"] = r->muted ();
				rows.push_back (std::move (row));
			}
		}
		return rows;
	}

	// Never change the domain of the session range when restoring it.
	void set_range_end (Location* range, timepos_t const& target) {
		std::unique_ptr<XMLNode> state (&range->get_state ());
		state->set_property ("end", target);
		if (range->set_state (*state, CURRENT_SESSION_FILE_VERSION)
		    || session.current_end_sample () != target.samples ()) {
			throw std::runtime_error ("session range mismatch");
		}
	}

	samplepos_t last_playlist_end () const {
		samplepos_t end = 0;
		auto routes = session.get_routes ();
		for (auto const& route : *routes) {
			auto track = std::dynamic_pointer_cast<Track> (route);
			if (!track || !track->playlist ()) continue;
			auto regions = track->playlist ()->region_list ();
			for (auto const& region : *regions) {
				end = std::max (end, region->position_sample () + region->length_samples ());
			}
		}
		return end;
	}

	void extend_range (Location* range, samplepos_t end) {
		const auto previous_end = range->end ();
		if (end > previous_end.samples ()) {
			// Location::set converts both endpoints to the session default,
			// even when the existing range is sample-based. Retain its own
			// domain. Round a musical end outwards to keep the last sample.
			timepos_t target (end);
			if (previous_end.time_domain () == Temporal::BeatTime) {
				target = timepos_t (target.beats ());
				if (target.samples () < end) {
					target = timepos_t (target.beats () + Temporal::Beats::ticks (1));
				}
			}
			set_range_end (range, target);
			if (session.current_end_sample () < end) {
				throw std::runtime_error ("take range mismatch");
			}
		}
	}

#include "film.inc"

	// One user-selected, closed PCM take per private copy. No paths supplied
	// by the protocol, no microphone or record arming in this process.
	void append_take () {
		auto path = file.path ().parent_path () / "DAWLab-Take.wav";
		require (!imported && fs::is_regular_file (path) && !fs::is_symlink (path)
		         && fs::hard_link_count (path) == 1 && fs::file_size (path) <= 256 * 1024 * 1024, "take_missing");
		SoundFileInfo info {};
		std::string error;
		require (AudioFileSource::get_soundfile_info (path, info, error)
		         && info.samplerate == session.sample_rate () && info.channels >= 1 && info.channels <= 2
		         && info.length > 0 && info.length <= session.sample_rate () * 180, "take_format");
		auto start = session.transport_sample ();
		require (start >= 0 && start <= session.current_end_sample ()
		         && start <= std::numeric_limits<samplepos_t>::max () - info.length, "invalid");
		require (session.master_out () && session.master_out ()->n_inputs ().n_audio () == 2, "stereo_master_required");
		const auto end = start + info.length;
		auto range = session.locations ()->session_range_location ();
		require (range && session.current_start_sample () <= start, "session_range_required");
		require (!range->locked () || end <= session.current_end_sample (), "locked_range");
		imported = true;
		ImportStatus status {};
		status.total = 1;
		status.current = 1;
		status.quality = SrcBest;
		status.paths.push_back (path);
		status.midi_track_name_source = SMFFileAndTrackName;
		session.import_files (status);
		// Once imported, failure must terminate this activation. The calling
		// worker discards its staging copy and retains the original recording.
		if (status.cancel || status.sources.size () != info.channels) {
			throw std::runtime_error ("take import failed");
		}
		for (auto const& src : status.sources) {
			if (!src || src->length ().samples () != info.length) {
				throw std::runtime_error ("take length mismatch");
			}
		}
		auto added = session.new_audio_track (info.channels, 2, nullptr, 1, "Take", PresentationInfo::max_order, Normal, false);
		if (added.size () != 1) {
			throw std::runtime_error ("take track creation failed");
		}
		auto track = added.front ();
		PBD::PropertyList whole;
		whole.add (ARDOUR::Properties::name, track->name ());
		whole.add (ARDOUR::Properties::start, timecnt_t (Temporal::AudioTime));
		whole.add (ARDOUR::Properties::length, status.sources.front ()->length ());
		whole.add (ARDOUR::Properties::whole_file, true);
		auto source_region = RegionFactory::create (status.sources, whole, true);
		if (!source_region) {
			throw std::runtime_error ("take source region failed");
		}
		PBD::PropertyList props;
		props.add (ARDOUR::Properties::name, RegionFactory::new_region_name (track->name ()));
		props.add (ARDOUR::Properties::whole_file, false);
		auto clip = RegionFactory::create (source_region, props, true);
		if (!clip) {
			throw std::runtime_error ("take region failed");
		}
		track->playlist ()->add_region (clip, timepos_t (start));
		if (clip->position_sample () != start || clip->length_samples () != info.length || armed ()) {
			throw std::runtime_error ("take readback mismatch");
		}
		extend_range (range, end);
		owner.await ([&] {
			return track->output ()->audio (0)->connected_to (session.master_out ()->input ()->audio (0).get ())
			    && track->output ()->audio (1)->connected_to (session.master_out ()->input ()->audio (1).get ());
		});
		tracks = session.get_tracks ();
		session.set_dirty ();
	}

	Json snapshot () const {
		Json rows = Json::array ();
		for (auto const& r : *tracks) {
			auto gain = r->gain_control ();
			auto mute = r->mute_control ();
			rows.push_back ({{"id", r->id ().to_s ()}, {"name", r->name ()},
			                 {"audio", bool (std::dynamic_pointer_cast<AudioTrack> (r))},
			                 {"gain", gain->get_value ()}, {"max_gain", gain->upper ()},
			                 {"muted", mute && mute->muted_by_self ()}, {"mute_writable", manual_control (mute)},
			                 {"writable", manual_gain (gain)}});
		}
		return {{"uuid", file.uuid (session)}, {"name", session.name ()}, {"rate", session.sample_rate ()},
		        {"block_size", session.get_block_size ()}, {"start", session.current_start_sample ()},
		        {"end", session.current_end_sample ()}, {"dirty", session.dirty ()}, {"tracks", rows},
		        {"cue_version",cue_version},{"review_version",review_version},{"follow_regions", follow_regions}, {"undo", cursor > 0}, {"redo", cursor < history.size ()}, {"transport", transport ()}};
	}

	void apply (std::shared_ptr<GainControl> const& gain, double value) {
		require (manual_gain (gain), "protected_gain");
		require (std::isfinite (value) && value >= gain->lower ());
		// Native VCA ratios can take an existing fader above its nominal
		// maximum. Only history can supply an out-of-range effective value.
		auto ratio = gain->get_masters_value ();
		if (gain->slaved () && (value > gain->upper () || value / ratio > gain->upper ())) {
			gain->set_double (value / ratio);
			gain->Changed (true, PBD::Controllable::NoGroup);
		} else {
			require (value <= gain->upper ());
			gain->set_value (value, PBD::Controllable::NoGroup);
		}
		if (std::abs (gain->get_value () - value) > 1e-6 * std::max (1.,value)) {
			throw std::runtime_error ("gain readback mismatch");
		}
		session.set_dirty ();
	}

	// Only the command owner touches the temporary change. Audition uses
	// exactly the same bounds, automation checks and controls as an edit.
	// Keep the first value for undo; never append per-motion history.
	std::unique_ptr<Change> audition;
	Json audition_key;
	bool sampling = false;

	void discard_audition () {
		if (!audition) return;
		bool clean = !session.dirty ();
		audition->apply (audition->before);
		gesture_gains.clear ();
		gesture_ports.reset ();
		audition.reset ();
		if (clean) session.set_clean ();
	}

	void edit (Change change, uint64_t& revision) {
		if (sampling) {
			bool clean = !session.dirty ();
			if (change.before != change.after) {
				change.apply (change.after);
				if (!audition) audition = std::make_unique<Change> (std::move (change));
			}
			if (clean) session.set_clean ();
			return;
		}
		if (audition) {
			// A matching mouse release commits directly from the last
			// audible value. Never jump back to the initial value first.
			if (audition->before == change.after) return discard_audition ();
			change.before = audition->before;
			audition.reset ();
		}
		if (change.before == change.after) return;
		change.apply (change.after);
		history.resize (cursor);
		history.push_back (std::move (change));
		++cursor;
		++revision;
	}

#include "keyboard.inc.h"
#include "preflight_cleanup.inc.h"
#include "live.inc.h"
#include "lsp_meter.inc.h"
#include "console.inc.h"
#include "load.inc.h"
#include "response.inc.h"
#include "recorder.inc.h"
#include "export.inc.h"
#include "fader_pass.inc.h"
#include "cycle.inc.h"
#include "midnam.inc.h"
#include "music.inc.h"
#include "subtitles.inc.h"
#include "review.inc.h"
#include "clips.inc.h"

public:
	// Profile only. Do not rewrite any existing strip or session XML.
	static MeterType meter_kind (std::string const& tag) {
		for (auto const& entry : meter_types ()) if (tag==entry.second) return entry.first;
		throw Rejected {"meter_type"};
	}
	Json meter_preferences (Json const& a) {
		require (a.is_array () && a.size ()==3 && a[0].is_number_unsigned () &&
		         a[0]<=320 && a[1].is_string () && a[2].is_string (), "meter_setup");
		auto speed=a[0].get<unsigned> ();
		switch (speed) {
		case 0: case 66: case 86: case 120: case 133: case 200: case 320: break;
		default: throw Rejected {"meter_falloff"};
		}
		auto track=meter_kind (a[1].get<std::string> ());
		auto bus=meter_kind (a[2].get<std::string> ());
		Config->set_meter_type_track (track);
		Config->set_meter_type_bus (bus);
		if (Config->get_meter_falloff ()!=speed/10.f) {
			PBD::Mutex::Lock lock (session.engine ().process_lock ());
			Config->set_meter_falloff (speed/10.f);
		}
		return true;
	}
	Surface (Session& s, Owner& ui, SnapshotFile& f, bool l, bool verify, unsigned fx)
	    : session (s), owner (ui), file (f), tracks (s.get_tracks ()), live (l), verify_mode (verify), plugins (fx) {
		require (s.missing_filesources (DataType::AUDIO).empty () &&
		         s.missing_filesources (DataType::MIDI).empty (), "missing_media");
		require (s.writable (), "read_only");
		require (!s.config.get_external_sync () && !armed (), "unsafe_transport");
		DAWLab::load_session_key (s); // Also accept a worker linked to the preceding libardour.
		s.allow_auto_play (false);
		owner.await ([&] { return stopped (); });
		verify_port_processors ();
		if (live) {
			session.LatencyUpdated.connect_same_thread (latency_signal, [flag=latency_changed] (bool) {
				flag->store (true, std::memory_order_release);
			});
			attach_master ();
			await_graph ();
			start_analysis ();
		}
	}

	~Surface () {
		try { finish_piano_keys (); } catch (...) {}
		close_windows ();
		stop_journal ();
		close_input_levels ();
		destroy_probe ();
		close_load_meter ();
		if (fader_pass) AutomationWatch::instance ().set_session (nullptr);
		feed.stop ();
		if (delivery) {
			try { advance_export (true); } catch (...) {}
		}
		if (!rta.empty ()) replace_rta ({});
		if (buffers) {
			PBD::Mutex::Lock lock (session.engine ().process_lock ());
			auto d = session.master_out ()->main_outs ();
			d->set_analysis_active (false);
			d->set_analysis_buffers ({});
		}
	}

	void stop () {
		end_scene ();
		if (!stopped ()) {
			session.request_stop ();
			owner.await ([&] { return stopped (); });
		}
	}

	Json execute (std::string const& op, Json const& args, uint64_t& revision) {
		bool const pair = op == "session.branch" || op == "mixer.gain" || op == "take.start" || op == "mixer.mute" || op == "live.output";
		bool const onset = op=="clip.find_onsets" || op=="clip.next_transient";
		bool const single = op=="console.inline" || op=="music.midnam" || op=="music.audition" || op=="music.source" || op=="music.keys" || op=="music.trace" || op=="console.input_levels" || op=="console.load" || op=="console.response" || op=="clip.loudness" || op=="clip.spectrum" || op=="console.meter_preferences" || op=="console.spectrum" || op=="cue.push" || op=="cue.edit" || op=="review.edit" || op=="console.ui_views" || op=="console.ui_atoms" || op=="console.ui_status" || op=="clip.inspect" || op=="clip.fx_list" || op=="clip.fx_wave" || onset || op == "transport.control" || op == "export.start" || op == "clip.find_silence" || op == "clip.shapes" || op == "clip.edit" || op == "film.sync" || op == "transport.seek" || op == "transport.auto_play" || op == "music.edit" || op == "music.scene" || op == "music.frame" || op == "console.edit" || op == "console.preview";
		require (args.size () == (pair ? 7 : single ? 6 : 5));
		if (live && op=="review.read") return review_read ();
		if (live && op == "music.audition") return play_piano_key (args[5]);
		// Deliver pending releases before graph, filter, history or transport changes.
		if (live && (!piano_keys.empty () || piano_flush) &&
		    (op == "session.close" || op == "session.save" || op == "session.branch" ||
		     op == "music.edit" || op == "console.edit" || op == "console.preview" ||
		     op == "mixer.undo" || op == "mixer.redo" || op == "export.start" ||
		     op == "music.scene" || op == "take.start" || op == "music.keys" ||
		     (op.find ("transport.") == 0 && op != "transport.status")))
			finish_piano_keys ();
		if (live && op=="console.meter_preferences") return meter_preferences (args[5]);
		if (live && op=="console.spectrum") return observe_rta (args[5]);
		if (live && op=="music.keys") return play_keys (args[5]);
		if (live && op=="music.trace") return trace_port (args[5]);
		if (live && op=="console.input_levels") return recorder_levels (args[5],revision);
		if (live && op=="console.load") return plugin_load (args[5]);
		if (live && op=="console.inline") return console_inline (args[5]);
		if (live && op=="console.response") {
			try {return plugin_response (args[5]);}
			catch (...) {close_probe (); throw;}
		}
		bool const ui_read=live && (op=="console.ui_views" || op=="console.ui_status" || op=="console.ui_atoms");
		if (live && fader_pass && op != "transport.status" && !ui_read &&
		    op != "session.snapshot" && op != "live.ports") {
			bool closing = op == "session.close";
			if (op == "transport.control" && args[5].is_object () && args[5].contains ("op")) {
				auto a = args[5];
				if (a["op"] == "automation.touch") {
					touch_fader (a);
					return transport ();
				}
				require (a["op"] == "automation.pass_end", "fader_pass_active");
				require (a.contains ("cancel") && a["cancel"].is_boolean ());
				finish_fader_pass (a["cancel"].get<bool> (), revision);
			} else {
				require (closing || op == "transport.stop", "fader_pass_active");
				finish_fader_pass (closing, revision);
			}
			return closing ? Json (true) : transport ();
		}
		if (verify_mode) {
			if (delivery) {
				advance_export (op=="session.close" || op=="export.cancel");
				require (!delivery || op=="export.poll","export_busy");
			}
			if (op=="export.cancel" || op=="export.poll") return export_result;
			if (op=="export.start") {
				check_banks (session);
				begin_export (args[5]);
				return export_result;
			}
		}
		if (live) {
			require (session.engine ().running (), "device_lost");
			if (requested_scene >= 0 && stopped ()) end_scene ();
			if (op == "console.preview" || op == "console.edit") {
				auto key = args[5];
				if (key.is_object ()) {
					key.erase ("value");
					if (key.contains ("op") && key["op"] == "console.values") {
						key.erase ("values");
						key.erase ("indices");
					}
				}
				if (audition && key != audition_key) discard_audition ();
				if (op == "console.preview") {
					if (key.is_null ()) return true;
					require (!armed () && !capture && !session.config.get_external_sync (), "protected_control");
					static std::set<std::string> const allowed = {"console.vca_gain","console.gain","console.trim","console.pan",
						"console.width","console.room_level","console.send_gain","console.send_pan","console.parameter","console.value","console.values","console.mix_recall","console.switch"};
					require (key.is_object () && key.contains ("op") && key["op"].is_string () &&
					         allowed.count (key["op"].get<std::string> ()), "unsupported_preview");
					audition_key = key;
					sampling = true;
					try {
						console_edit (args[5], revision);
					} catch (...) {
						sampling = false;
						discard_audition ();
						throw;
					}
					sampling = false;
					return true;
				}
			} else if (audition && op != "transport.status" && !ui_read && op != "session.snapshot" &&
			           op != "music.snapshot" && op != "music.midnam" && op != "music.source" && op != "console.displays" && op != "clip.shapes" && !onset && op != "clip.inspect" && op != "clip.fx_list" && op != "clip.fx_wave" && op != "clip.spectrum" && op != "clip.loudness" && op != "clip.find_silence" &&
			           op != "session.regions" && op != "music.frame" && op != "live.ports") {
				discard_audition ();
			}
			if (op == "live.ports") {
				return ports ();
			}
			if (op == "live.output") {
				require (!capture, "record_armed");
				require (graph_editable (), "stop_first");
				require (args[5].is_string () && args[6].is_string ());
				select_output ({args[5].get<std::string> (), args[6].get<std::string> ()});
				return ports ();
			}
			if (op == "take.start") {
				require (requested_scene < 0, "stop_first");
				// Old clients supply just a port. A track target is opt-in, never
				// silently redirect a missing or protected target to another track.
				const auto& target=args[5];
				bool existing=target.is_object ();
				bool loops = existing && target.contains ("loop") && target["loop"] == true;
				bool timed = existing && target.contains ("lead");
				require (!timed || (!loops && target["lead"].is_string () && target["lead"]!=""),"invalid_lead");
				require (args[6].is_number_unsigned () &&
				         args[6].get<uint64_t> () <= static_cast<uint64_t> (session.sample_rate () / 2));
				if (existing) {
					require (target.size ()==((loops || timed) ? 3u:2u) && target.contains ("input") && target.contains ("track") &&
					         target["input"].is_string () && target["track"].is_string () &&
					         (loops || timed || !target["track"].get<std::string> ().empty ()), "invalid_track");
				} else require (target.is_string ());
				require (!capture, "record_armed");
				correction = args[6].get<samplepos_t> ();
				start_take (existing ? target["input"].get<std::string> () : target.get<std::string> (),
				            existing ? target["track"].get<std::string> () : std::string (), loops,
				            timed ? target["lead"].get<std::string> () : std::string ());
				++revision;
				return snapshot ();
			}
			if (capture && (op == "take.finish" || op == "take.abort" || op == "session.close" || op == "transport.stop")) {
				auto const error = finish_take (op=="take.abort");
				++revision;
				if (error) throw Rejected {error};
				if (op == "take.finish") {
					auto result = snapshot ();
					auto plugins = take_end.since (take_begin);
					if (!plugins.empty ()) result["transport"]["capture_plugins"] = std::move (plugins);
					return result;
				}
				if (op == "take.abort") return snapshot ();
			}
			if (capture) {
				require (op == "transport.status" || ui_read || op == "session.snapshot", "record_armed");
				require (capture_inputs_ready (), "input_lost");
			}
			require (op != "take.append", "live");
		}
		if ((live || verify_mode) && op == "music.snapshot") {
			auto data = music ();
			require (data.dump ().size () < 4000000, "music_limit");
			return data;
		}
		if ((live || verify_mode) && op == "clip.shapes") return clip_shapes (args[5]);
		if (live && op=="clip.fx_wave") return waveform_fx (args[5],revision);
		if (live && (op=="clip.inspect" || op=="clip.fx_list")) return inspect_region (args[5],revision,op=="clip.fx_list");
		if (live && onset) return analyze_onsets (args[5], revision, op=="clip.next_transient");
		if (live && (op == "clip.spectrum" || op == "clip.loudness")) return analyze_selection (args[5],revision,op == "clip.loudness");
		if (live && op == "clip.find_silence") return strip_silence (args[5],revision,false);
		if (live && op == "console.displays") return console_displays ();
		if (live && op == "music.midnam") return midnam (args[5]);
		if (live && op == "music.source") {
			auto data = midi_source_query (args[5]);
			require (data.dump ().size () < 4000000, "music_limit");
			return data;
		}
		if (live && op == "music.frame") {
			require (args[5].is_number_unsigned () && args[5] <= 1000000000);
			return Temporal::timepos_t (Temporal::Beats::ticks (args[5].get<int64_t> ())).samples ();
		}
		if (live && op == "music.scene") return scene (args[5]);
		if (op == "session.regions") {
			return regions ();
		}
		if (op == "session.snapshot") {
			return snapshot ();
		}
		if (op == "transport.status" || ui_read) {
			auto result = transport ();
			if (live) {
				report_windows_audio (result);
				report_native_audio (result);
			}
			if (live && !capture && !delivery && !fader_pass && windows_changed.exchange (false)) {
				session.set_dirty ();
				result["windows_changed"]=true;
			}
			if (live && !capture && !delivery && latency_changed->exchange (false, std::memory_order_acq_rel)) {
				Json changed = Json::object ();
				auto routes = session.get_routes ();
				for (auto const& r : *routes) {
					if (r->is_monitor () || r->is_auditioner ()) continue;
					for (auto const& p : visible_chain (r)) {
						if (auto fx = std::dynamic_pointer_cast<PluginInsert> (p))
							changed[fx->id ().to_s ()] = fx->signal_latency ();
					}
				}
				if (!changed.empty ()) result["insert_latency"] = std::move (changed);
			}
			if (rta_new) result["spectrum_trace"]=rta_frame ();
			if (op=="console.ui_views" && !capture) {
				auto const& views=args[5];
				require (views.is_array () && views.size ()<=9);
				Json editors=Json::array ();
				for (auto const& v:views) {
					require (v.is_array () && v.size ()==3 && v[2].is_boolean ());
					auto levels=editor_levels (Json::array ({v[0],v[1]}),v[2].get<bool> ());
					if (!levels.is_null ()) editors.push_back (std::move (levels));
				}
				result["editors"]=std::move (editors);
			} else if (op!="transport.status" && !capture) {
				result["editor"]=editor_levels (args[5],op=="console.ui_atoms");
			}
			feed.sweep ();
			if (live && capture && !traces.empty ()) append_trace (result);
			if (live && recording_midi ()) append_midi_trace (result);
			return result;
		}
		if (op == "session.close") {
			stop ();
			return true;
		}
		if (op == "transport.stop") {
			stop ();
			return transport ();
		}
		require (!armed (), "record_armed");
		require (!session.config.get_external_sync (), "external_sync");
		if (live && op == "transport.control") return transport_control (args[5]);
		if (op == "transport.play") {
			if (!session.transport_rolling ()) {
				require (stopped () && session.transport_sample () < session.current_end_sample (), "cannot_play");
				if (live) attach_master ();
				session.request_roll ();
				owner.await ([&] {
					return session.transport_rolling () ||
					       (stopped () && session.transport_sample () >= session.current_end_sample ());
				});
			}
			return transport ();
		}
		if (live && op == "console.edit") {
			try {
				console_edit (args[5], revision);
			} catch (...) {
				discard_audition ();
				throw;
			}
			return snapshot ();
		}
		// MIDI import and every other clip edit still require a stopped transport.
		if (live && op == "clip.edit" && args[5].is_object () &&
		    args[5].contains ("op") && (args[5]["op"] == "clip.import_batch" || args[5]["op"] == "clip.import_stamped") &&
		    args[5].contains ("midi") && args[5]["midi"] == false && graph_editable ()) {
			clip_edit (args[5], revision);
			return snapshot ();
		}
		bool const live_history = live && graph_editable () &&
		    ((op == "mixer.undo" && cursor > 0 && history[cursor - 1].live_wiring) ||
		     (op == "mixer.redo" && cursor < history.size () && history[cursor].live_wiring));
		require (stopped () || live_history, "stop_first");
		if (op == "transport.seek") {
			require (args[5].is_number_unsigned () && session.current_end_sample () >= 0 &&
			         args[5].get<uint64_t> () <= static_cast<uint64_t> (session.current_end_sample ()));
			auto pos = args[5].get<samplepos_t> ();
			if (pos != session.transport_sample ()) {
				session.request_locate (pos, false, MustStop);
				owner.await ([&] { return stopped () && session.transport_sample () == pos; });
			}
			return transport ();
		}
		if (live && op == "cue.push") return cue_push (args[5]);
		if (live && op == "review.edit") {
			review_edit (args[5],revision);
		} else if (live && op == "cue.edit") {
			cue_edit (args[5],revision);
		} else if (live && op == "clip.edit") {
			clip_edit (args[5], revision);
		} else if (live && op == "film.sync") {
			film_sync (args[5]);
			++revision;
		} else if (live && op == "music.edit") {
			music_edit (args[5], revision);
		} else if (op == "take.append") {
			append_take ();
			++revision;
		} else if (op == "mixer.gain" || (live && op == "mixer.mute")) {
			require (args[5].is_string ());
			auto it = std::find_if (tracks->begin (), tracks->end (), [&] (auto const& r) {
				return args[5] == r->id ().to_s ();
			});
			require (it != tracks->end (), "unknown_track");
			if (op == "mixer.gain") {
				require (args[6].is_number ());
				channel_gain (*it,args[6].get<double> (),revision);
			} else {
				require (args[6].is_boolean ());
				if (linked_switch (*it,false,args[6].get<bool> (),revision)) return snapshot ();
				auto mute = (*it)->mute_control ();
				require (manual_control (mute), "protected_mute");
				edit ({[this, mute] (double v) {
					require (manual_control (mute), "protected_mute");
					session.set_control (mute, v, PBD::Controllable::NoGroup);
					owner.await ([&] { return mute->muted_by_self () == bool (v); }, "mute timeout");
					session.set_dirty ();
				}, double (mute->muted_by_self ()), double (args[6].get<bool> ())}, revision);
			}
		} else if (live && op == "transport.auto_play") {
			require (args[5].is_boolean ());
			edit ({[this] (double v) {
				session.config.set_auto_play (bool (v));
				session.set_dirty ();
			}, double (session.config.get_auto_play ()), double (args[5].get<bool> ())}, revision);
		} else if (op == "mixer.undo") {
			require (cursor > 0, "empty_history");
			auto& change = history[cursor - 1];
			change.apply (change.before);
			--cursor;
			++revision;
		} else if (op == "mixer.redo") {
			require (cursor < history.size (), "empty_history");
			auto& change = history[cursor];
			change.apply (change.after);
			++cursor;
			++revision;
		} else if (live && op == "session.branch") {
			require (args[5].is_string () && args[6].is_boolean () && !audition);
			file.branch (session,args[5].get<std::string> (),args[6].get<bool> ());
			++revision;
		} else if (op == "session.save") {
			file.save (session);
			++revision;
		} else {
			throw Rejected {"unknown_op"};
		}
		return snapshot ();
	}
};

// Shared by the scanner and the live engine. Only expose the studio catalog.
static void scan_native (Profile const& profile) {
	auto bank = fs::canonical ("/proc/self/exe").parent_path () / "lv2";
	auto paths = native_bank (bank.parent_path (),engine_resources () / "build/libs/LV2",profile.dir).string ();
	if (fs::is_directory (bank)) paths += ":" + bank.string ();
	include_box_effects (bank.parent_path (),fs::path (profile.dir) / "lv2",paths);
	setenv ("LV2_PATH", paths.c_str (), 1);
	include_vst3_index (bank.parent_path ());
	require (PluginManager::instance ().load_studio_catalog ({"/usr/lib/vst3/rnnoise.vst3","/usr/lib/vst3/lsp-plugins.vst3"}), "plugin_catalog");
}
// Bound requests before parsing. Never dispatch a partial last line after EOF.
class Peer {
	int output;
	std::string pending;
	size_t request_limit = 4096;
	std::string instance = PBD::UUID ().to_s ();
	uint64_t next = 0;
	uint64_t id = 0;
	uint64_t revision = 0;

	bool line (std::string& value, Owner* owner) {
		for (;;) {
			if (owner) {
				owner->pump ();
				pump_windows ();
			}
			auto n = pending.find ('\n');
			if (n != std::string::npos) {
				require (n < request_limit);
				value = pending.substr (0, n);
				pending.erase (0, n + 1);
				return true;
			}
			require (pending.size () < request_limit);
			pollfd input {STDIN_FILENO, POLLIN, 0};
			int ready = poll (&input, 1, owner ? 10 : -1);
			if (!ready || (ready < 0 && errno == EINTR)) {
				continue;
			}
			require (ready > 0, "io");
			char data[4096];
			ssize_t bytes = read (STDIN_FILENO, data, sizeof data);
			if (bytes <= 0) {
				return false;
			}
			pending.append (data, bytes);
		}
	}

	void send (Json reply) {
		reply["v"] = 1;
		reply["id"] = id;
		reply["version"] = {{"instance", instance}, {"revision", revision}};
		auto wire = reply.dump () + "\n";
		for (size_t pos = 0; pos < wire.size ();) {
			ssize_t n = write (output, wire.data () + pos, wire.size () - pos);
			if (n < 0 && errno == EINTR) {
				continue;
			}
			if (n <= 0) {
				throw std::runtime_error ("client disconnected");
			}
			pos += n;
		}
	}

	Json parse (std::string const& raw) {
		id = next;
		Json q = Json::parse (raw, nullptr, false);
		require (q.is_array () && q.size () >= 5 && q[1].is_number_unsigned ());
		id = q[1].get<uint64_t> ();
		require (q[0].is_number_unsigned () && q[0] == 1, "incompatible");
		require (id == next, "sequence");
		++next;
		require (q[2] == (id ? instance : "") && q[3].is_number_unsigned () && q[4].is_string (), "activation");
		require (q[3] == revision || q[4] == "transport.stop" || q[4] == "session.close" ||
		         q[4] == "session.snapshot" || q[4] == "transport.status", "stale");
		return q;
	}

public:
	explicit Peer (int fd) : output (fd) {}

	void fail (const char* code) {
		send ({{"error", code}});
	}

	void run (fs::path const& file, bool live, bool verify) {
		std::string raw;
		if (!line (raw, nullptr)) {
			return;
		}
		auto hello = parse (raw);
		require (hello.size () == 5 && hello[4] == "hello", "incompatible");
		Json ops = {"session.open", "session.open_offline", "session.snapshot", "transport.status", "transport.seek",
		            "transport.play", "transport.stop", "mixer.gain", "mixer.undo", "mixer.redo",
		            "session.save", "session.close", "session.regions", "take.append"};
		if (live) {
			ops = {"session.open", "session.snapshot", "session.regions", "session.save", "session.close",
			       "transport.status", "transport.play", "transport.stop", "transport.seek",
			       "transport.auto_play", "mixer.gain", "mixer.mute", "mixer.undo", "mixer.redo", "live.ports", "live.output", "take.start", "take.finish", "take.abort"};
		}
		if (live || verify) {
			ops.push_back ("music.snapshot");
			ops.push_back ("clip.shapes");
		}
		if (live) { ops.push_back ("cue.push"); ops.push_back ("cue.edit"); ops.push_back ("review.read"); ops.push_back ("review.edit"); }
		if (live) ops.push_back ("session.branch");
		if (live) ops.push_back ("clip.edit");
		if (live) ops.push_back ("transport.control");
		if (verify) {
			ops.push_back ("session.open_render_copy");
			ops.push_back ("export.start");
			ops.push_back ("export.smf");
			ops.push_back ("export.cancel");
			ops.push_back ("export.poll");
		}
		if (live) { ops.push_back ("clip.spectrum"); ops.push_back ("clip.loudness"); ops.push_back ("clip.find_silence"); ops.push_back ("clip.find_onsets"); ops.push_back ("clip.next_transient"); ops.push_back ("clip.inspect"); ops.push_back ("clip.fx_list"); ops.push_back ("clip.fx_wave"); }
		if (live) {
			ops.push_back ("film.sync");
			ops.push_back ("music.edit");
			ops.push_back ("location.midi_scene");
			ops.push_back ("music.expression");
			ops.push_back ("music.interpolation");
			ops.push_back ("music.tuning");
			ops.push_back ("music.audition");
			ops.push_back ("music.note_mode");
			ops.push_back ("music.source");
			ops.push_back ("music.crop");
			ops.push_back ("music.pattern_store");
			ops.push_back ("music.sequence");
			ops.push_back ("music.note_insert");
			ops.push_back ("music.mpe");
			ops.push_back ("music.mpe_quantize");
			ops.push_back ("music.program");
			ops.push_back ("music.midnam");
			ops.push_back ("transport.midi_replace");
			ops.push_back ("music.scene");
			ops.push_back ("music.frame");
			ops.push_back ("console.edit");
			ops.push_back ("console.pin_wire");
			ops.push_back ("console.pin_map");
			ops.push_back ("console.pin_live");
			ops.push_back ("console.pin_memory");
			ops.push_back ("console.pin_ports");
			ops.push_back ("console.strict_io");
			ops.push_back ("console.output_count");
			ops.push_back ("console.pan_bypass");
			ops.push_back ("console.send_link");
			ops.push_back ("console.send_external");
			ops.push_back ("device.send_pair");
			ops.push_back ("device.create_pair");
			ops.push_back ("console.io_add");
			ops.push_back ("console.io_remove");
			ops.push_back ("console.io_level");
			ops.push_back ("device.io_patch");
			ops.push_back ("console.port_insert");
			ops.push_back ("console.port_remove");
			ops.push_back ("device.insert_pair");
			ops.push_back ("device.insert_enable");
			ops.push_back ("device.insert_measure");
			ops.push_back ("console.pin_mix");
			ops.push_back ("device.pin_patch");
			ops.push_back ("device.bundle");
			ops.push_back ("device.input_bank_checked");
			ops.push_back ("device.forget");
			ops.push_back ("console.patch_bank");
			ops.push_back ("console.create_octet");
			ops.push_back ("console.instrument");
			if (has_fluid ()) ops.push_back ("console.soundfont");
			ops.push_back ("console.midi_filter");
			ops.push_back ("console.midi_chase");
			ops.push_back ("console.scene_link");
			ops.push_back ("console.port_hints");
			ops.push_back ("console.preview");
			ops.push_back ("console.meter_preferences");
			ops.push_back ("console.spectrum");
			ops.push_back ("console.input_levels");
			ops.push_back ("console.load");
			ops.push_back ("console.response");
			ops.push_back ("music.keys");
			ops.push_back ("music.trace");
			ops.push_back ("console.ui_views");
			ops.push_back ("console.ui_status");
			ops.push_back ("console.ui_atoms");
			ops.push_back ("console.displays");
			ops.push_back ("console.inline");
		}
		// A single drawing gesture needs one bounded, atomic message.
		if (live) request_limit = 64 * 1024;
		send ({{"result", {{"max_request", request_limit}, {"minor", live || verify ? 8 : 2}, {"pid", getpid ()}, {"build", ARDOUR::revision},
		                   {"unit", "samples"}, {"backend", live ? "JACK" : "Dummy"}, {"shape_rows", 1}, {"ops", ops}}}});
		if (!line (raw, nullptr)) {
			return;
		}
		auto open = parse (raw);
		const bool render_copy = verify && open[4] == "session.open_render_copy";
		const bool offline = render_copy || open[4] == "session.open_offline";
		require (open.size () == 5 && (open[4] == "session.open" || offline));
		Lock lock (file.parent_path ());
		require ((!live || !offline) && (!verify || offline), "incompatible");
		Profile profile (live);
		Runtime runtime;
		Owner ui;
		unsigned plugins = 0;
		ExpectedRegionFx expected;
		PluginRequirements required;
		if (verify || live) {
			scan_native (profile);
			load_windows_catalog ();
		} else {
			require (PluginManager::instance ().load_studio_catalog ({}), "plugin_catalog");
		}
		unsigned io_count=0;
		auto rate = check_copy (file, live, verify, render_copy, io_count, plugins, expected, required);
		SnapshotFile snapshot (file);
		for (auto const& id:required.vst) {
			require (admitted_strip (id),"missing_plugin");
			if (windows_classes.count (id)) windows_used=true;
		}
		if (plugins || live) Session::set_disable_all_loaded_plugins (false);
		auto engine = runtime.engine;
		require (engine, "init");
		if (live) {
			Config->set_restore_hardware_connections (false);
			Config->set_loop_is_mode (false);
			// Surface owns the undo log, including overwritten automation at
			// a drop location. Never also move it from DiskReader callbacks.
			Config->set_automation_follows_regions (false);
			Config->set_processor_usage (4);
			Config->set_io_thread_count (2);
			require (engine->set_backend ("JACK/Pipewire", "DAW Lab", "") ||
			         engine->set_backend ("JACK", "DAW Lab", ""), "no_jack_backend");
		} else {
			/* Use the very same pre-configured Dummy backend as Ardour's
			 * SessionUtils::load_session for off-line rendering. With a normal
			 * client name the emulated hardware can add a 272-frame latency
			 * pre-roll slice at 1024 frames. That changes the blocks seen by
			 * instruments even when absolute note positions are identical. */
			require (engine->set_backend ("None (Dummy)", verify ? "Unit-Test" : "DAW Lab", "") != nullptr, "dummy");
		}
		// Match an ordinary cold ardour9-export graph at 48 kHz / 1024:
		// after the engine's cache warmup, four settle cycles and two
		// callbacks while start_audio_export waits for the butler.
		// Do not let the 20x driver or client RPC delays add idle cycles.
		// The ACE reverb feedback path retains its denormal protection
		// signal across silent cycles. Direct and isolated LV2 instances
		// must see the same number of them, including on an LV2-only bus.
		bool const cold = render_copy && (!required.vst.empty () || required.ace_reverb);
		const uint32_t settle = cold ? 6 : 4;
		if (cold) {
			require (ARDOUR::prepare_cold_export (*engine, settle), "dummy");
		}
		if (offline) {
			// Only the import and verification workers opt in. Keep the
			// normal initialization cycles and half-second session fade,
			// but run them on the accelerated clock of the Dummy backend.
			auto backend = engine->current_backend ();
			const auto drivers = backend->enumerate_drivers ();
			const std::string fast ("20x Speed");
			if (std::find (drivers.begin (), drivers.end (), fast) != drivers.end ()) {
				require (!backend->set_driver (fast), "dummy");
			}
		}
		if (live) {
			require (!engine->start (), "jack");
			require (engine->sample_rate () == rate, "rate_mismatch");
		} else {
			require (!engine->set_sample_rate (rate) && !engine->start (), "dummy");
		}
		Session session (*engine, file.parent_path (), file.stem ());
		auto warm = engine->processed_samples () + settle * session.get_block_size ();
		ui.await ([&] { return engine->processed_samples () >= warm; });
		if (plugins) check_banks (session, &ui, !render_copy);
		snapshot.restore (session);
		require (!plugins || session.unknown_processors ().empty (), "missing_plugin");
		require (session.io_plugs ()->size ()==io_count,"missing_plugin");
		verify_region_fx (expected);
		Surface surface (session, ui, snapshot, live, verify, plugins);
		send ({{"result", true}});
		while (line (raw, &ui)) {
			try {
				auto request = parse (raw);
				auto op = request[4].get<std::string> ();
				require (!offline || op != "transport.play", "offline");
				Json reply = Json::object ();
				reply["result"] = surface.execute (op, request, revision);
				send (std::move (reply));
				if (op == "session.close") {
					return;
				}
			} catch (Rejected const& e) {
				fail (e.code);
			}
		}
		surface.execute ("session.close", Json::array ({1,0,0,0,0}), revision);
	}
};

// SES-01. The client owns a fresh private staging directory. Use the same
// Session constructor as Ardour's session_utils/new_session.cc, with no
// template or hardware access. A user-named directory must not exist.
void create_session (const fs::path& file, MeterType master_meter) {
	auto dir=file.parent_path (), parent=dir.parent_path ();
	auto name=dir.filename ().string ();
	require (file.is_absolute () && file.extension ()==".ardour" && file.stem ()==dir.filename () &&
	         !name.empty () && name.size ()<=160 && name[0]!='.' && name.back ()!='.' &&
	         name.find_first_of ("<>:\"/\\|?*") == std::string::npos && g_utf8_validate (name.c_str (),name.size (),nullptr) &&
	         std::none_of (name.begin (),name.end (),[] (unsigned char c) {return c<32;}) &&
	         parent.filename ().string ().rfind ("dawlab-",0)==0 && parent==fs::canonical (parent),"invalid_name");
	Lock lock (parent);
	struct stat st;
	require (::stat (parent.c_str (),&st)==0 && st.st_uid==geteuid () && !(st.st_mode&0077) &&
	         fs::is_empty (parent) && ::lstat (dir.c_str (),&st)<0 && errno==ENOENT,"not_empty");
	Profile profile (false);
	Runtime runtime;
	Owner ui;
	require (PluginManager::instance ().load_studio_catalog ({}), "plugin_catalog");
	auto engine=runtime.engine;
	require (engine && engine->set_backend ("None (Dummy)", "DAW Lab", "") &&
	         !engine->set_sample_rate (48000) && !engine->start (),"dummy");
	Config->set_input_auto_connect (ManualConnect);
	Config->set_output_auto_connect (ManualConnect);
	Config->set_meter_type_master (master_meter);
	BusProfile stereo;
	stereo.master_out_channels=2;
	Session session (*engine,dir,name,&stereo);
	engine->set_session (&session);
	auto warm=engine->processed_samples ()+4*session.get_block_size ();
	ui.await ([&] {return engine->processed_samples ()>=warm;});
	require (session.master_out () && session.sample_rate ()==48000,"missing_master");
	session.config.set_default_time_domain (Temporal::AudioTime);
	session.config.set_jack_time_master (false);
	session.set_session_range_is_free (false);
	session.set_session_extents (Temporal::timepos_t (samplepos_t (0)),Temporal::timepos_t (samplepos_t (48000*60*5)));
	// Mark only our own empty template. Never infer this from an existing project's length.
	session.extra_xml ("DAWLabTemplate", true)->set_property ("empty-range", true);
	require (!session.save_state (name) && fs::is_regular_file (file),"save_failed");
}

} // namespace

#ifdef VST3_SUPPORT
#include "vst3_editor.inc.h"
#endif
#if defined(VST3_SUPPORT) && defined(LXVST_SUPPORT)
#include "windows_editor.inc.h"
#else
namespace {
static void pump_windows () {}
static void close_windows () {}
static bool editor_active (std::string const&) { return false; }
static void show_windows (std::shared_ptr<PluginInsert> const&,std::string const&,bool,float) { throw Rejected {"unsupported_plugin"}; }
}

#endif

int main (int argc, char** argv) {
#ifdef VST3_SUPPORT
	if (argc == 3 && std::string (argv[2]) == "--vst3-editor") {
		try {
			return run_vst3_editor (argv[1]);
		} catch (...) {
			std::cerr << "DAW Lab: unable to open isolated VST3 UI\n";
			return 12;
		}
	}
#endif
	// Keep libardour and third-party diagnostics off the response pipe.
	int fd = fcntl (STDOUT_FILENO, F_DUPFD_CLOEXEC, 3);
	bool create = (argc==3 || argc==4) && std::string (argv[2])=="--create";
	bool live = argc == 3 && std::string (argv[2]) == "--live";
	bool verify = argc == 3 && std::string (argv[2]) == "--verify";
	if ((argc != 2 && !live && !verify && !create) || fd < 0 || dup2 (STDERR_FILENO, STDOUT_FILENO) < 0) {
		return 2;
	}
	std::signal (SIGPIPE, SIG_IGN);
	try {
        if (argc==2 && std::string (argv[1])=="--scan-native") {
            Profile profile (false);
            Runtime runtime;
            Owner ui;
            scan_native (profile);
            auto packet=effect_catalog ().dump ()+"\n";
            auto n=write (fd,packet.data (),packet.size ());
            return n==ssize_t (packet.size ()) ? 0:1;
        }
		Peer peer (fd);
		try {
			if (create) create_session (argv[1],argc==4 ? Surface::meter_kind (argv[3]) : MeterK14);
			else peer.run (argv[1], live, verify);
		} catch (Rejected const& e) {
			peer.fail (e.code);
			return 1;
		}
		return 0;
	} catch (std::exception const& e) {
		std::cerr << "lab-engine: " << e.what () << '\n';
	} catch (...) {
		std::cerr << "lab-engine: session failure\n";
	}
	return 1;
}
