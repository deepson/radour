// SPDX-License-Identifier: GPL-3.0-or-later
// PIN-01. Strict I/O belongs to a Route, not to an individual insert.
// Route::try_configure_processors_unlocked may shrink output ports. Only
// enable when the master width already keeps every output available.
static bool automatic_audio (Insert const& fx) {
    if (!pin_capable (fx) || fx->custom_cfg () || fx->is_instrument () ||
        fx->has_sidechain () || fx->thru_map ().n_total () || fx->get_count ()>2 ||
        !fx->plugin ()->get_info () || fx->plugin ()->get_info ()->reconfigurable_io ()) return false;
    auto in=fx->input_streams (), out=fx->output_streams ();
    auto sinks=fx->natural_input_streams (), sources=fx->natural_output_streams ();
    auto main=sinks.n_audio ()-fx->sidechain_input_pins ().n_audio ();
    if (!main || main>2 || sources.n_audio ()!=main ||
        !in.n_audio () || in.n_audio ()>2 || !out.n_audio () || out.n_audio ()>2 ||
        in.n_midi () || out.n_midi () || sinks.n_midi () || sources.n_midi ()) return false;
    // Compare the actual maps, including wire edits made in automatic mode.
    // The mono-to-stereo split repeats channel 0 only in flexible mode.
    for (uint32_t n=0;n<fx->get_count ();++n) {
        auto input=fx->input_map (n), output=fx->output_map (n);
        uint32_t pos=main*n;
        for (uint32_t j=0;j<sinks.n_audio ();++j) {
            bool valid=false;
            auto actual=input.get (DataType::AUDIO,j,&valid);
            if (fx->plugin ()->describe_io_port (DataType::AUDIO,true,j).is_sidechain) {
                if (valid) return false;
                continue;
            }
            if (pos<in.n_audio ()) {
                if (!valid || actual!=pos) return false;
            } else if (fx->strict_io () || main<2) {
                if (valid) return false;
            } else if (!valid || actual!=0) return false;
            ++pos;
        }
        for (uint32_t j=0;j<sources.n_audio ();++j) {
            bool valid=false;
            auto actual=output.get (DataType::AUDIO,j,&valid);
            auto expected=n*sources.n_audio ()+j;
            if (valid!=(expected<out.n_audio ()) || (valid && actual!=expected)) return false;
        }
    }
    return true;
}

void strict_audio (Strip const& r,bool enabled,uint64_t& revision) {
    require (stopped () && graph_editable (),"stop_first");
    auto old=r->strict_io ();
    if (enabled==old) return;
    edit ({[this,r](double value) {
        require (stopped () && graph_editable (),"stop_first");
        auto master=session.master_out ();
        require (master && !r->is_singleton () && !r->is_foldbackbus () &&
                 master->n_inputs ().n_audio ()==2 && !r->n_inputs ().n_midi () &&
                 r->n_inputs ().n_audio ()>=1 && r->n_inputs ().n_audio ()<=2 &&
                 r->n_outputs ().n_audio ()==2 && !r->n_outputs ().n_midi (),"strict_wiring");
        for (auto const& p:visible_chain (r)) {
            if (p==r->amp () || p==r->peak_meter ()) continue;
            require (automatic_audio (std::dynamic_pointer_cast<PluginInsert> (p)),"strict_wiring");
        }
        require (r->set_strict_io (bool (value)),"incompatible_pins");
        await_graph ();
        session.set_dirty ();
    },double (old),double (enabled)},revision);
}
