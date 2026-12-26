// SPDX-License-Identifier: GPL-3.0-or-later
// REG-06/07. Private display copy, no playlist writes or edits on the playing
// insert. The client owns a fresh temporary directory for the lifetime of the
// projection. No audio or path is accepted from a script or the public API.
Json waveform_fx (Json const& a, uint64_t revision) {
    require (stopped () && !capture && !sampling && !audition && requested_scene<0 && !armed (),"stop_first");
    require (a.contains ("region") && a["region"].is_string () &&
             a.contains ("cache") && a["cache"].is_string ());
    auto const folder=a["cache"].get<std::string> ();
    require (folder.size ()==23 && folder.compare (0,11,"dawlab-fxw-")==0 &&
             folder.find_first_not_of ("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",11)==std::string::npos,"invalid_stage");
    auto r=find_waveform_region (a["region"]);
    auto const channels=r->n_channels ();
    auto const frames=r->length_samples ();
    auto const rate=session.sample_rate ();
    auto const quantum=session.get_block_size ();
    require (r->has_region_fx () && !r->whole_file () && channels>0 && channels<=2 &&
             frames>0 && frames<=rate*30 && frames*channels<=2880000,"preview_limit");
    // The engine replaces TMPDIR with its private plug-in profile. The
    // desktop uses the same system root as Profile::mkdtemp above.
    auto dir=fs::path ("/tmp")/folder;
    int fd=::open (dir.c_str (),O_DIRECTORY|O_RDONLY|O_CLOEXEC|O_NOFOLLOW);
    require (fd>=0,"invalid_stage");
    struct stat stats;
    bool safe=::fstat (fd,&stats)==0 && stats.st_uid==::geteuid () && (stats.st_mode & 077)==0;
    int out=safe ? ::openat (fd,"display.wav",O_WRONLY|O_CREAT|O_EXCL|O_CLOEXEC|O_NOFOLLOW,0600) : -1;
    ::close (fd);
    require (out>=0,"invalid_stage");
    SF_INFO spec{};
    spec.channels=channels;
    spec.samplerate=rate;
    spec.format=SF_FORMAT_WAV|SF_FORMAT_FLOAT;
    std::unique_ptr<SNDFILE,decltype (&sf_close)> sink (sf_open_fd (out,SFM_WRITE,&spec,SF_TRUE),sf_close);
    if (!sink) { ::close (out); throw Rejected {"preview_write"}; }
    auto const deadline=std::chrono::steady_clock::now ()+150ms;
    auto clone=clone_audio (r,false);
    require (clone && clone->n_region_fx ()==r->n_region_fx (),"missing_plugin");
    clone->set_muted (false);
    // read_at takes a lifetime reference to the parent playlist. This weak
    // link does not add the clone to the playlist or the session region map.
    clone->set_playlist (r->playlist ());
    auto const block=std::min<samplecnt_t> (frames,131072);
    std::vector<Sample> buf(block),mix(block),stereo(block*channels);
    std::vector<float> gain(block);
    // Allow plug-ins with control smoothing to reach their starting
    // value before the first block, as during Ardour's read-ahead.
    if (block>1) {
        auto const gain0=clone->scale_amplitude ();
        clone->set_scale_amplitude (0.f); // never echo a duplicate of the first syllable
        auto const n=std::min<samplecnt_t> (block-1,4096);
        require (clone->read_at (buf.data (),mix.data (),gain.data (),clone->position_sample (),n,0)==n,"preview_read");
        clone->set_scale_amplitude (gain0);
    }
    for (samplecnt_t pos=0;pos<frames;pos+=block) {
        require (std::chrono::steady_clock::now ()<deadline, "preview_timeout");
        auto n=std::min<samplecnt_t> (frames-pos,block);
        for (uint32_t ch=0;ch<channels;++ch) {
            std::fill (buf.begin (),buf.end (),0.f);
            require (clone->read_at (buf.data (),mix.data (),gain.data (),clone->position_sample ()+pos,n,ch)==n,
                     "preview_read");
            for (samplecnt_t i=0;i<n;++i) {
                require (std::isfinite (buf[i]),"preview_invalid");
                stereo[i*channels+ch]=buf[i];
            }
        }
        require (sf_writef_float (sink.get (),stereo.data (),n)==n,"preview_write");
    }
    require (quantum==session.get_block_size (),"preview_changed");
    require (clone->n_region_fx ()==r->n_region_fx (),"missing_plugin");
    require (!sf_close (sink.release ()),"preview_write");
    return {{"revision",revision},{"region",a["region"]},{"frames",frames},{"channels",channels},{"rate",rate},{"block_size",quantum}};
}
