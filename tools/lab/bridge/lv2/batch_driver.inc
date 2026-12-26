// SPDX-License-Identifier: GPL-3.0-or-later
// Inserted only in the probe's temporary copy of session_utils/export.cc.
	auto handler = session->get_export_handler ();
	auto trial = std::getenv ("D9_TRIAL");
	if (!trial) {
		return -1;
	}
	std::string mode (trial);
	bool const single = mode.find ("single") != std::string::npos;
	bool const old = mode.find ("legacy") == 0;
	bool const short_write = mode.find ("short") != std::string::npos;
	if (short_write) {
		/* B: 79653 frames * 8 bytes of raw float fit. The final normalized
		 * RIFF needs 88 more bytes, so its last stereo frame cannot fit. */
		const rlimit limit {637304, 637304};
		if (signal (SIGXFSZ, SIG_IGN) == SIG_ERR || setrlimit (RLIMIT_FSIZE, &limit)) {
			return -1;
		}
	}
	auto second = handler->add_timespan ();
	if (second < tsp) {
		std::swap (tsp, second); // config_map orders keys by shared_ptr
	}
	tsp->set_range (0, 12289);
	tsp->set_range_id ("first");
	tsp->set_name ("A");
	second->set_range (16384, end);
	second->set_range_id ("last");
	second->set_name ("B");
	fnp->include_format_name = true;
	fnp->include_timespan = true;
	fmp->set_name ("Raw");
	fmp->set_normalize (false);
	fmp->set_tag (false);
	fmp->set_analyse (false);
	auto peak = handler->add_format_copy (fmp);
	peak->set_name (mode == "duplicate" ? "Raw" : "Peak");
	peak->set_normalize (true);
	peak->set_normalize_loudness (false);
	peak->set_normalize_dbfs (-6.020599913f);
	if (mode == "unsupported") {
		peak->set_with_cue (true);
	}
	for (auto const& span : {tsp, second}) {
		if (single && span == second) {
			break;
		}
		for (auto const& format : {fmp, peak}) {
			if (short_write && span == second && format == fmp) {
				continue;
			}
			auto filename = handler->add_filename_copy (fnp);
			if (short_write && span == second) {
				filename->include_format_name = false;
			}
			filename->set_timespan (span);
			handler->add_export_config (span, ccp, format, filename, b);
		}
	}
	Session::Exported.connect_same_thread (exported, [] (std::string range, std::string path, bool, samplepos_t start) {
		/* Even a valid old WAV must not fool the notification test. */
		bool complete = true;
		for (std::string const file : {"A_Raw.wav", "A_Peak.wav", "B_Raw.wav", "B_Peak.wav"}) {
			struct stat st;
			if (::stat (("/case/out/" + file).c_str (), &st) ||
			    st.st_size != (file.front () == 'A' ? 98400 : 637312)) {
				complete = false;
			}
		}
		std::cout << "D9 exported " << range << " " << path << " " << start
		          << (complete ? " ready" : " partial") << std::endl;
	});
	if ((old ? handler->do_export () : handler->do_wav_batch ()) != 0) {
		return -1;
	}
