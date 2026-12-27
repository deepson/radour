// SPDX-License-Identifier: GPL-3.0-or-later
// MIDI-06. Only the installed patchfiles directory is a source of names.
// Index the short XML headers on the first explicit request. Do not start
// Ardour's global loader or retain hundreds of instrument trees in memory.
struct DeviceFile {
    std::string maker;
    fs::path file;
};
std::map<std::string,DeviceFile> device_files;
std::shared_ptr<MIDI::Name::MIDINameDocument> device_names;

void index_devices () {
    auto dir=engine_resources ()/"share/patchfiles";
    require (fs::is_directory (dir) && fs::canonical (dir)==dir,"missing_midnam");
    std::set<fs::path> sorted;
    for (auto const& entry : fs::directory_iterator (dir)) {
        auto const& file=entry.path ();
        if (file.extension ()==".midnam" && !entry.is_symlink () && entry.is_regular_file ()) {
            sorted.insert (file);
        }
    }
    for (auto const& file : sorted) {
        auto reader=std::unique_ptr<xmlTextReader,decltype (&xmlFreeTextReader)> (
            xmlReaderForFile (file.c_str (),nullptr,XML_PARSE_NONET|XML_PARSE_NOERROR|XML_PARSE_NOWARNING),
            xmlFreeTextReader);
        std::string maker;
        // ExtendingDeviceNames files mention compatible models, but the
        // native reader only registers complete MasterDeviceNames. Never
        // let the alphabetically first expansion hide the actual device.
        bool master=false;
        auto r=reader.get ();
        while (r && xmlTextReaderRead (r)==1) {
            if (xmlTextReaderNodeType (r)!=XML_READER_TYPE_ELEMENT) continue;
            auto name_tag=xmlTextReaderConstLocalName (r);
            if (!name_tag) continue;
            std::string_view tag (reinterpret_cast<char const*> (name_tag));
            if (xmlTextReaderDepth (r)==1) {
                master=tag=="MasterDeviceNames";
                maker.clear ();
                continue;
            }
            if (!master || xmlTextReaderDepth (r)!=2) continue;
            if (tag=="CustomDeviceMode" || tag=="ChannelNameSet") break;
            bool manufacturer=tag=="Manufacturer";
            if (!manufacturer && tag!="Model") continue;
            std::unique_ptr<xmlChar,xmlFreeFunc> text (xmlTextReaderReadString (r),xmlFree);
            if (!text || !*text || xmlStrlen (text.get ())>256) continue;
            std::string name (reinterpret_cast<char const*> (text.get ()));
            if (manufacturer) maker=name;
            else device_files.emplace (name,DeviceFile {maker,file});
        }
    }
    require (!device_files.empty (),"missing_midnam");
}

Json midnam (Json const& a) {
    require (stopped () && !capture && !armed (),"stop_first");
    auto number=[&] (char const* key,int lo,int hi) {
        require (a.contains (key) && a[key].is_number_integer () && a[key]>=lo && a[key]<=hi,"invalid_midnam");
        return a[key].get<int> ();
    };
    require (a.is_object () && a.size ()==5 && a.contains ("model") && a.contains ("mode") &&
             a["model"].is_string () && a["mode"].is_string (),"invalid_midnam");
    auto model=a["model"].get<std::string> ();
    auto mode=a["mode"].get<std::string> ();
    int channel=number ("channel",0,15);
    int bank=number ("bank",-1,16383);
    int program=number ("program",-1,127);
    require (model.size ()<=256 && mode.size ()<=256,"invalid_midnam");
    if (device_files.empty ()) index_devices ();
    if (model.empty ()) {
        require (mode.empty () && bank==-1 && program==-1,"invalid_midnam");
        auto rows=Json::array ();
        for (auto const& [name,file] : device_files) rows.push_back ({file.maker,name});
        return {{"models",rows}};
    }

    auto found=device_files.find (model);
    require (found!=device_files.end (),"unknown_midnam_model");
    auto const& file=found->second.file;
    if (!device_names || device_names->file_path ()!=file.string ()) {
        require (!fs::is_symlink (file) && fs::is_regular_file (file) &&
                 fs::canonical (file)==file,"missing_midnam");
        device_names=std::make_shared<MIDI::Name::MIDINameDocument> (file.string ());
    }
    auto device=device_names->master_device_names (model);
    require (bool (device),"unknown_midnam_model");
    auto const& modes=device->custom_device_mode_names ();
    if (mode.empty () && !modes.empty ()) mode=modes.front ();
    require (std::find (modes.begin (),modes.end (),mode)!=modes.end (),"unknown_midnam_mode");
    auto assignment=device->custom_device_mode_by_name (mode);
    require (bool (assignment),"unknown_midnam_mode");
    auto set=device->channel_name_set (assignment->channel_name_set_name_by_channel (channel));
    auto banks=Json::array (),programs=Json::array (),patches=Json::array (),controls=Json::array (),notes=Json::array ();
    if (set) {
        // A PatchMIDICommands element can override the enclosing bank.
        // Match GTK's patch selector and use the parsed key of each patch.
        std::map<int,std::string> groups;
        std::map<std::pair<int,int>,std::pair<std::string,std::string>> all;
        for (auto const& group : set->patch_banks ()) {
            for (auto const& patch : group->patch_name_list ()) {
                int id=patch->bank_number ();
                auto added=groups.emplace (id,group->name ());
                if (added.first->second!=group->name ()) added.first->second.clear ();
                all[{id,patch->program_number ()}]={patch->name (),group->name ()};
                if (bank<0) bank=id;
                if (id==bank && program<0) program=patch->program_number ();
            }
        }
        for (auto const& [n,name] : groups) banks.push_back ({n,name});
        for (auto const& [id,info] : all) {
            if (id.first==bank) programs.push_back ({id.second,info.first});
            patches.push_back ({id.first,id.second,info.first,info.second});
        }
        if (auto list=device->control_name_list (set->control_list_name ())) {
            for (auto const& [n,cc] : list->controls ()) {
                if (n<=127) controls.push_back ({n,cc->name ()});
            }
        }
        for (int n=0;n<128;++n) {
            auto name=device->note_name (mode,channel,std::max (0,bank),std::max (0,program),n);
            if (!name.empty ()) notes.push_back ({n,name});
        }
    }
    return {{"model",model},{"maker",found->second.maker},{"mode",mode},{"modes",modes},
            {"set",set ? set->name () : ""},{"channel",channel},{"bank",bank},{"program",program},
            {"banks",banks},{"programs",programs},{"patches",patches},{"controls",controls},{"notes",notes}};
}
