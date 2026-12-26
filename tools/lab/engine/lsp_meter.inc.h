// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-04. DSP -> native LSP editor only. The session owner drains Ardour's
// existing SPSC ring. The helper has its own URID namespace, so annotate the
// actual URID fields of each object. Never rewrite numbers in audio vectors.
struct MeterPacket {
    ARDOUR::URIMap& map;
    uint8_t const* data;
    std::vector<uint8_t> frame;
    unsigned patches=0;

    uint32_t word (uint32_t off) {
        uint32_t v;
        memcpy (&v,data+off,sizeof v);
        return v;
    }
    void append (uint32_t v) {
        auto const* p=reinterpret_cast<uint8_t const*> (&v);
        frame.insert (frame.end (),p,p+4);
    }
    char const* id (uint32_t off) {
        auto n=word (off);
        if (!n) return "";
        auto uri=map.id_to_uri (n);
        if (!uri || ++patches>512) return nullptr;
        auto len=strlen (uri);
        if (!len || len>512 || frame.size ()+8+len>180224) return nullptr;
        append (off);
        append (len);
        frame.insert (frame.end (),uri,uri+len);
        return uri;
    }
    bool visit (uint32_t pos, uint32_t end, unsigned depth) {
        if (depth>6 || pos>end || end-pos<8 || word (pos)!=end-pos-8) return false;
        auto type=id (pos+4);
        if (!type) return false;
        pos+=8;
        if (!strcmp (type,LV2_ATOM__Object) || !strcmp (type,LV2_ATOM__Blank)) {
            if (end-pos<8 || !id (pos) || !id (pos+4)) return false;
            pos+=8;
            while (pos<end) {
                if (end-pos<16 || !id (pos) || !id (pos+4)) return false;
                pos+=8;
                auto size=word (pos);
                if (size>end-pos-8 || !visit (pos,pos+8+size,depth+1)) return false;
                pos+=8+((size+7)&~7u);
            }
            return pos==end;
        }
        if (!depth) return false;
        if (!strcmp (type,LV2_ATOM__Vector)) {
            if (end-pos<8 || word (pos)!=4 || (end-pos)%4) return false;
            auto child=id (pos+4);
            return child && (!strcmp (child,LV2_ATOM__Float) || !strcmp (child,LV2_ATOM__Int));
        }
        if (!strcmp (type,LV2_ATOM__URID)) return end-pos==4 && id (pos);
        if (!strcmp (type,LV2_ATOM__Bool) || !strcmp (type,LV2_ATOM__Int) || !strcmp (type,LV2_ATOM__Float))
            return end-pos==4;
        if (!strcmp (type,LV2_ATOM__Double) || !strcmp (type,LV2_ATOM__Long)) return end-pos==8;
        return false;
    }
    bool pack (uint32_t port,uint32_t size) {
        if (size<16 || size>163840 || port>=4096) return false;
        frame.reserve (size+1024);
        append (0x314d564c); // LVM1
        append (port);
        append (size);
        append (0);
        frame.insert (frame.end (),data,data+size);
        if (!visit (0,size,0)) return false;
        memcpy (frame.data ()+12,&patches,4);
        return true;
    }
};

struct MeterFeed {
    std::weak_ptr<ARDOUR::LV2Plugin> current;
    uint32_t input=0,output=0,mesh=0;
    struct Batch {
        ARDOUR::URIMap& map;
        uint32_t port,mesh;
        size_t used=0;
        // A mesh replaces the previous snapshot of the same graph.
        std::map<uint32_t,std::vector<uint8_t>> latest;
    };
    static void send (void* ctx, uint32_t port,uint32_t size,uint32_t format,void const* data) {
        auto& batch=*static_cast<Batch*> (ctx);
        if (!data || port!=batch.port || format!=batch.map.urids.atom_eventTransfer ||
            size<sizeof (LV2_Atom_Object) || size>163840) return;
        LV2_Atom_Object obj;
        memcpy (&obj,data,sizeof obj);
        // Ignore time:Position emitted on each processing cycle and any
        // state, messages, file paths or scalar values outside this feed.
        if (!obj.body.id || obj.body.otype!=batch.mesh || obj.atom.type!=batch.map.urids.atom_Object ||
            obj.atom.size!=size-sizeof (LV2_Atom) || (batch.latest.size ()>=40 && !batch.latest.count (obj.body.id))) return;
        auto& copy=batch.latest[obj.body.id];
        if (batch.used-copy.size ()+size>196608) return;
        batch.used=batch.used-copy.size ()+size;
        auto* p=static_cast<uint8_t const*> (data);
        copy.assign (p,p+size);
    }
    bool notify (ARDOUR::LV2Plugin& plug,bool on) {
        auto& map=plug.uri_map ();
        auto uri=plug.unique_id ()+(on?"/ui_connect":"/ui_disconnect");
        LV2_Atom_Object msg {{sizeof (LV2_Atom_Object_Body),map.urids.atom_Object},
            {map.uri_to_id (uri.c_str ()),map.uri_to_id ("http://lsp-plug.in/types/lv2/types#UINotification")}};
        return plug.write_from_ui (input,map.urids.atom_eventTransfer,sizeof msg,reinterpret_cast<uint8_t const*> (&msg));
    }
    void stop () {
        if (auto active=current.lock ()) notify (*active,false);
        current.reset ();
    }
    void poll (std::shared_ptr<ARDOUR::LV2Plugin> const& plug, Json& result) {
        if (!plug || !plug->has_message_output () || plug->unique_id ().find ("http://lsp-plug.in/plugins/lv2/")!=0) {
            stop ();
            return;
        }
        if (current.lock ()!=plug) {
            stop ();
            mesh=plug->uri_map ().uri_to_id ("http://lsp-plug.in/types/lv2/types#Mesh");
            input=plug->port_index ("in_ui");
            output=plug->port_index ("out_ui");
            if (input>=4096 || output>=4096) return;
            plug->enable_ui_emission ();
            // No stale output after closing and reopening a helper.
            plug->emit_to_ui (nullptr,[] (void*,uint32_t,uint32_t,uint32_t,void const*) {});
            if (!notify (*plug,true)) return;
            current=plug;
        }
        result["graphs"]=Json::array ();
        Batch batch {plug->uri_map (),output,mesh,0,{}};
        plug->emit_to_ui (&batch,send);
        size_t used=0;
        for (auto const& item:batch.latest) {
            if (item.second.empty ()) continue;
            MeterPacket packet {batch.map,item.second.data (),{}};
            if (!packet.pack (output,item.second.size ()) || used+packet.frame.size ()>196608) continue;
            std::unique_ptr<gchar,decltype (&g_free)> encoded (g_base64_encode (packet.frame.data (),packet.frame.size ()),&g_free);
            result["graphs"].push_back (encoded.get ());
            used+=packet.frame.size ();
        }
    }
};
// A UI notification has to be paired with the same plugin's disconnect.
// Reordering the visible windows must not tear down the other analysers.
struct MeterBank {
    std::map<std::string,MeterFeed> by_insert;
#ifdef VST3_SUPPORT
    std::map<std::string,LspDisplay::Source> vst;
    void poll (std::string const& id,std::shared_ptr<ARDOUR::VST3Plugin> const& plug,Json& result) {
        if (seen.insert (id).second) vst[id].poll (plug,result);
    }
#endif
    std::set<std::string> seen;
    void poll (std::string const& id,std::shared_ptr<ARDOUR::LV2Plugin> const& plug,Json& result) {
        if (!seen.insert (id).second) return;
        by_insert[id].poll (plug,result);
    }
    void sweep () {
        for (auto it=by_insert.begin ();it!=by_insert.end ();) {
            if (seen.count (it->first)) {++it;continue;}
            it->second.stop ();
            it=by_insert.erase (it);
        }
#ifdef VST3_SUPPORT
        for (auto it=vst.begin ();it!=vst.end ();) {
            if (seen.count (it->first)) ++it;
            else it=vst.erase (it);
        }
#endif
        seen.clear ();
    }
    void stop () {
        seen.clear ();
        sweep ();
    }
};
MeterBank feed;
