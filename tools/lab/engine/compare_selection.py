#!/usr/bin/env python3
"""Compare the five reference gestures on the unmodified synthetic Studio.
Usage: compare_selection.py <stock-* directory, 3840x2016> <--selections directory>.
GPUI has an extra 56 physical pixels of client-side decorations at 2x.
"""
from pathlib import Path
import sys
from PIL import Image

LANES = ((462, 552), (558, 660), (668, 786), (794, 900))
EDGES = ((1000, 1559), (2000, 2219), (1720, 1919))
CASES = {"two": (2, [0]), "disjoint": (2, [0, 1]), "more": (3, [0, 1, 2]),
         "toggle": (3, [1, 2]), "inverse": (-3, [1, 2])}


def boundaries(path, top):
    with Image.open(path) as raw:
        assert raw.width == 3840, path
        rgb = raw.convert("RGB").load()
    observed = []
    for lo, hi in LANES:
        def line(x):
            pixels = [rgb[x, y + top] for y in range(lo, hi, 3)]
            # Ignore the blue GTK cursor. GPUI highlights the hovered edge in pink.
            return sum((r > 180 and g < 125 and b < 140 and r > g + 85)
                       for r, g, b in pixels) > len(pixels) * .65
        observed.append([x for x in range(960, 2250) if x != 1128 and line(x)])
    return observed


def compare(stock, gpui):
    total = 0
    for name, (count, indexes) in CASES.items():
        edges = sorted(x for index in indexes for x in EDGES[index])
        expected = [edges if ((i < abs(count)) == (count > 0)) else []
                    for i in range(len(LANES))]
        for path, top in [(stock / f"stock-{name}.png", 0), (gpui / f"{name}.png", 56)]:
            actual = boundaries(path, top)
            assert actual == expected, (path, actual, expected)
        total += sum(map(len, expected))
        print("PASS", name, expected)
    print(f"{total} matching interval edges across {len(CASES)*len(LANES)} lane states")


def compare_objects(stock, gpui):
    def segments(path, offset):
        with Image.open(path) as raw:
            assert raw.width == 3840, path
            image = raw.convert("RGB")
            rgb = image.load()
        for row in (530, 635):
            sections = []
            for x in range(1000, 2500):
                r, g, b = rgb[x, offset + row]
                # Burgundy selection and amber waveform. Bridge the playhead.
                if r - g >= 40 and b < 90:
                    if not sections or x - sections[-1][1] > 4:
                        sections.append([x, x])
                    else:
                        sections[-1][1] = x
            yield [p for p in sections if p[1] - p[0] > 8]

    for name in ("objects", "objects-move", "objects-dup", "objects-shift"):
        a = list(segments(stock / f"stock-{name}.png", 0))
        b = list(segments(gpui / f"{name}.png", 56))
        print(name, a, b)
        assert all(a) and all(len(g) == len(s) for s, g in zip(a, b)), name
        assert all(abs(x-y) <= 1 for s, g in zip(a, b) for p, q in zip(s, g)
                   for x, y in zip(p, q)), name


def compare_ripple(stock, gpui):
    """Compare GPUI sample positions to the actual 48 kHz Studio XML."""
    import json
    from xml.etree import ElementTree
    recorded = json.loads((gpui / "ripple.json").read_text())
    total, exact = 0, 0
    for name in ("close", "slidepaste", "talk-pair"):
        root = ElementTree.parse(stock / f"stock-ripple-{name}.ardour")
        for index, owner in enumerate(("213", "281")):
            active, = root.findall(f"./Playlists/Playlist[@orig-track-id='{owner}']")
            actual = []
            for region in active.findall("Region"):
                length, pos = region.attrib["length"].split("@")
                assert pos.startswith("a") and length.startswith("a")
                actual.append([round(int(p[1:]) / 5880) for p in (pos, length)])
            captured = recorded[name][index]
            assert len(actual) == len(captured), (name, owner)
            for i, (a, b) in enumerate(zip(sorted(actual), captured)):
                total += 1
                assert a[1] == b[1], (name, owner, i, a, b)
                if a[0] == b[0]:
                    exact += 1
                    continue
                # One observed tick rounding in GTK. Do not waive any
                # other offset and keep the exact sample in the new editor.
                print("DIFF", name, owner, i, "Ardour", a, "GPUI", b)
                assert (name, owner, i, a[0], b[0]) == ("talk-pair", "281", 3, 586075, 586080)
    print(f"{exact}/{total} identical starts, {total}/{total} identical lengths")


def compare_layers(stock, gpui):
    """Sample waveform contrast, including covered and uncovered parts.
    The two themes have different ink colours. 'X' means exposed, 's'
    shadowed, '.' no material. Measure only interiors, outside borders.
    """
    from statistics import median
    cases = {
        "pair": [".XXXX.", "..sssX"],
        "three": ["XXXX..", ".sssX.", "..sssX"],
        "through": ["XXXX..", ".XXXX.", "..sssX"],
    }
    total = 0
    for name, rows in cases.items():
        for path, top in [(stock / f"stock-stack-{name}.png", 0), (gpui / f"stack-{name}.png", 56)]:
            with Image.open(path) as raw:
                assert raw.width == 3840
                image = raw.convert("RGB")
                rgb = image.load()
            for i, expected in enumerate(rows):
                y = 460 + top + int(i*150/len(rows))
                actual = ""
                for x in (995, 1043, 1093, 1160, 1216, 1266):
                    contrast = median(max(rgb[j,k][0]-rgb[j,k][1]
                                          for k in range(y+3, y+150//len(rows)-3))
                                      for j in range(x, x+36))
                    actual += "X" if contrast > 24 else "s" if contrast > 5 else "."
                assert actual == expected, (path, i, actual, expected)
                total += len(actual)
        print("PASS", name, rows)
    print(total, "stack cells on both screens")


def compare_mixes(stock, gpui):
    import xml.etree.ElementTree as ET

    def delta(xml):
        first, second = xml.findall("./MixerScenes/MixerScene")
        a, b = [{v.get("id"): float(v.get("value")) for v in m} for m in (first, second)]
        assert a.keys() == b.keys()
        return {k: (a[k], b[k]) for k in a if a[k] != b[k]}

    ref = delta(ET.parse(stock / "stock-scene-all.ardour"))
    assert set(ref) == {"234", "308"}  # Studio Nika gain and Yan mute
    found = 0
    for path in gpui.glob("dawlab-*/Studio/Studio.ardour"):
        xml = ET.parse(path)
        if not xml.findall("./MixerScenes/MixerScene"):
            continue
        actual = delta(xml)
        assert ref.keys() == actual.keys()
        error = max(abs(x-y) for k in ref for x, y in zip(actual[k], ref[k]))
        assert error < 1.e-7, (actual, ref)
        found += 1
        print("PASS", path.parent.parent.name, "changed", actual, "max error", error)
    assert found >= 2, "Need original and independent Lua save"


def compare_order(stock, gpui):
    import xml.etree.ElementTree as ET

    def track(path):
        with Image.open(path) as raw:
            assert raw.width == 3840
            rgb = raw.convert("RGB")
            pixels = rgb.load()
            ys = []
            for y in range(415, 1140):
                r, g, b = pixels[266, y]
                if r > 100 and r - g > 43 and abs(g-b) < 13:
                    ys.append(y)
            assert len(ys) == ys[-1]-ys[0]+1, path
            return ys[0], ys[-1]

    for key in ("order-editor", "order-up", "track-bigger", "track-small", "track-blue"):
        expected = track(stock / f"stock-{key}.png")
        got = tuple(y - 56 for y in track(gpui / f"{key}.png"))
        assert max(abs(a-b) for a,b in zip(got, expected)) <= 1, (key, got, expected)
        print("PASS", key, expected, got)

    def metadata(path):
        rows = ET.parse(path).findall("./Routes/Route")
        visible = [r for r in rows if r.get("id") in ("213", "281", "349")]
        order = sorted(visible, key=lambda r:int(r.find("PresentationInfo").get("order")))
        lead = next(r for r in visible if r.get("id") == "213")
        return ([r.get("id") for r in order], lead.find("PresentationInfo").get("color"), lead.findtext("Comment"))

    layout = metadata(stock / "stock-order-moved.ardour")[0]
    _, color, comment = metadata(stock / "stock-order-comment.ardour")
    assert layout == ["281", "349", "213"] and color == str(0x565695ff) and comment == "m\nx"
    assert (layout, color, comment) in [metadata(p) for p in gpui.glob("dawlab-*/Studio/Studio.ardour")]
    print("PASS native presentation order, RGBA color and multi-line comment")


def compare_groups(stock, gpui):
    import xml.etree.ElementTree as ET

    def native(path):
        tree = ET.parse(path)
        fields = {}
        for ctrl in tree.findall("./Routes/Route//Controllable"):
            if ctrl.get("id") in {"234", "302"}:
                fields[ctrl.get("id")] = float(ctrl.get("value"))
        assert len(fields) == 2, path
        return [fields[k] for k in ("234", "302")]

    for key, db in (("off", (0, -6)), ("relative", (-12, -18)), ("absolute", (-9, -9))):
        expected = native(stock / f"stock-group-{key}.ardour")
        assert all(abs(n - 10**(d/20))<1e-6 for n,d in zip(expected,db))
        print("PASS native", key, expected)
    ref = ET.parse(stock / "stock-group-absolute.ardour").find("./RouteGroups/RouteGroup")
    found = 0
    for path in gpui.glob("dawlab-*/Studio/Studio.ardour"):
        g = ET.parse(path).find("./RouteGroups/RouteGroup")
        if g is None:
            continue
        for key in ("name", "gain", "relative", "mute", "solo", "active", "select", "color", "monitoring", "recenable"):
            assert g.get(key) == ref.get(key), (path, key, g.get(key), ref.get(key))
        assert set(g.get("routes").split()) == set(ref.get("routes").split())
        error = max(abs(x-y) for x,y in zip(native(path), expected))
        assert error < 1e-6
        found += 1
        print("PASS", path.parent.parent.name, "group XML and linked gains, max error", error)
    assert found >= 2
    for path, top in [(stock / "stock-group-pair.png", 0), (gpui / "group-pair.png", 56)]:
        with Image.open(path) as raw:
            image = raw.convert("RGB")
            def lit(x):
                pixels = image.crop((x-42, 1266+top, x+42, 1294+top))
                return sum(n for n, (r,g,b) in pixels.getcolors(4096)
                           if r>135 and g>120 and b<100) > 550
            assert [lit(x) for x in (636,856,1076)] == [True,True,False], path
    print("PASS both mute lamps, third remains off")


def compare_edges(stock, gpui):
    import xml.etree.ElementTree as ET

    def native(path):
        regions = [r for r in ET.parse(path).findall("./Playlists/Playlist/Region")
                   if r.get("name") in {"Ника · 01", "Ника · 02"}]
        assert len(regions) == 2, path
        return sorted(regions, key=lambda r: r.get("name"))

    def curve(r, edge):
        text = r.findtext(edge + "/AutomationList/events")
        assert text, edge
        return [(int(t[1:]), float(v)) for t,v in zip(*[iter(text.split())]*2)]

    def bounds(r):
        duration, start = [int(x[1:]) for x in r.get("length").split("@")]
        return start, start + duration, int(r.get("start")[1:])

    expected = native(stock / "stock-edge-join.ardour")
    assert curve(expected[0], "FadeOut")[-1][0] == curve(expected[1], "FadeIn")[-1][0] == 36000*5880
    assert curve(expected[1], "FadeOut")[-1][0] == 28799*5880
    seen = 0
    for path in gpui.glob("dawlab-*/Studio/Studio.ardour"):
        pair = native(path)
        if bounds(pair[1])[0] != 149280*5880:
            continue
        observed = []
        knots = 0
        for a,b in zip(expected, pair, strict=True):
            for x,y in zip(bounds(a),bounds(b)):
                observed.append(abs(x-y)/5880)
            for edge in ("FadeIn", "FadeOut", "InverseFadeIn", "InverseFadeOut"):
                ref = curve(a, edge)
                got = curve(b, edge)
                assert ref == got, (edge, len(ref), len(got), ref[-1], got[-1])
                knots += len(ref)
        # Native selection snaps to a nearby musical tick in Studio.
        assert max(observed) <= 5, observed
        print("PASS", path.parent.parent.name, knots, "exact fade knots, max edit offset", max(observed), "samples")
        seen += 1
    assert seen >= 2


def compare_repeat(stock, gpui):
    import xml.etree.ElementTree as ET

    def layout(path):
        regions = []
        for pl in ET.parse(path).findall("./Playlists/Playlist"):
            for r in pl.findall("Region"):
                if not r.get("name", "").startswith(("Ника", "Ян")):
                    continue
                length, at = [int(x[1:]) for x in r.get("length").split("@")]
                regions.append((pl.get("id"), at, length, int(r.get("start")[1:]), r.get("source-0")))
        return sorted(regions)

    expected = layout(stock / "stock-repeat-pair.ardour")
    assert len({at for _,at,_,_,_ in expected if at//5880 in {204000,261600,297600,355200}}) == 4
    seen = 0
    for path in gpui.glob("dawlab-*/Studio/Studio.ardour"):
        rows = layout(path)
        if len(rows) < len(expected):
            continue
        assert rows == expected, path
        seen += 1
        print("PASS", path.parent.parent.name, "two tracks, four copies, exact playlist, media, position, duration and offset")
    assert seen >= 2
    tail, = [length for _,at,length,_,_ in layout(stock / "stock-repeat-one.ardour") if at == 268800*5880]
    print("GTK 2.5 trailing region length", tail/5880, "samples. GPUI test requires 26400.")


def compare_silence(stock, gpui):
    import xml.etree.ElementTree as ET

    def cuts(path):
        spans = []
        for r in ET.parse(path).findall("./Playlists/Playlist/Region"):
            if not r.get("name", "").startswith("Ника · 01"):
                continue
            fields = tuple(r.get(key) for key in ("length", "start", "source-0", "scale-amplitude",
                                                    "fade-in-active", "fade-out-active"))
            curves = tuple((r.findtext(edge+"/AutomationList/events") or "").split()
                           for edge in ("FadeIn", "FadeOut", "InverseFadeIn", "InverseFadeOut"))
            spans.append((fields, curves))
        return sorted(spans)

    # Inspect the bottom of the actual selected region below its title.
    # Yellow marks the four gaps. Ignore the one-pixel region border.
    def retained(path, top):
        with Image.open(path) as raw:
            image = raw.convert("RGB")
            return {x for x in range(1089,1307) if image.getpixel((x,542+top))[1]<61}

    kept = retained(stock / "stock-silence-preview.png", 0)
    gp = retained(gpui / "silence-preview.png", 56)
    assert len(kept)==16 and len(kept ^ gp)<=2, (kept, gp)
    print("PASS preview", 218-len(kept ^ gp), "of 218 columns match")
    ref = cuts(stock / "stock-silence-cut.ardour")
    assert len(ref) == 3
    found = 0
    for path in gpui.glob("dawlab-*/Studio/Studio.ardour"):
        actual = cuts(path)
        if len(actual) != 3:
            continue
        assert actual == ref, path
        found += 1
        print("PASS", path.parent.parent.name, "three regions, start, length, offset, source, gain and all fade points")
    assert found >= 2


def compare_splice(stock,gpui):
    import xml.etree.ElementTree as ET
    def pan(path):
        lane=ET.parse(path).find("./Routes/Route[@name='Ника']//AutomationList[@automation-id='pan-azimuth']")
        if lane is not None and lane.get("state")=="Play":
            words=lane.findtext("events").split()
            return [(int(t[1:])//5880,float(v)) for t,v in zip(words[::2],words[1::2])]
    reference=pan(stock/"stock-paste-pasted.ardour")
    assert len(reference)==26 and reference[:14]==pan(stock/"stock-paste-cut.ardour")
    actual=[row for path in gpui.glob("dawlab-*/Studio/Studio.ardour") if (row:=pan(path))]
    assert len(actual)==2
    for row in actual:
        assert len(row)==26
        error=[abs(t-u) for (t,_),(u,_) in zip(row,reference)]
        assert max(error)<=5 and sum(x==0 for x in error)>=14
        assert max(abs(a-b) for (_,a),(_,b) in zip(reference,row))<=1.e-7
        print("PASS 26 pan levels, exact positions",error.count(0),"worst offset",max(error),"samples")
    for step in ("range","cut","pasted"):
        def red(path,top):
            with Image.open(path) as raw:
                rgb=raw.convert("RGB")
                return [x for x in range(1650,2650) if rgb.getpixel((x,top))[0]>rgb.getpixel((x,top))[1]+18]
        a=red(stock/("stock-paste-"+step+".png"),687)
        b=red(gpui/("paste-"+step+".png"),677)
        print("RANGE",step,len(a),len(b))
        if step=="range":
            assert len(a)>=434 and len(set(a)^set(b))<=4
        else:
            assert not a and not b


def compare_strokes(stock,gpui):
    import xml.etree.ElementTree as ET
    def pan(path):
        lane=ET.parse(path).find("./Routes/Route[@name='Ника']//AutomationList[@automation-id='pan-azimuth']")
        if lane is not None and lane.get("state")=="Play":
            words=lane.findtext("events").split()
            return [(t,float(v)) for t,v in zip(words[::2],words[1::2])]
    reference=pan(stock/"stock-stroke-ctrl.ardour")
    assert len(reference)==20 and reference[:16]==pan(stock/"stock-stroke-line.ardour")
    actual=[row for path in gpui.glob("dawlab-*/Studio/Studio.ardour") if (row:=pan(path))]
    assert len(actual)==2
    for row in actual:
        assert [x for x,_ in row]==[x for x,_ in reference]
        error=max(abs(a-b) for (_,a),(_,b) in zip(reference,row,strict=True))
        assert error<=1.e-7,error
        print("PASS freehand and Ctrl drag, 20 pan positions including all four guards, max error",error)


def compare_follow(stock, gpui):
    import xml.etree.ElementTree as ET

    def state(path):
        root=ET.parse(path)
        r=root.find("./Playlists/Playlist/Region[@name='Ника · 01']")
        pan=root.find("./Routes/Route[@name='Ника']//AutomationList[@automation-id='pan-azimuth']")
        if pan is None or pan.get("state")!="Play":
            return None
        def sample(t):
            assert t.startswith("a") and int(t[1:])%5880==0
            return int(t[1:])//5880
        vals=pan.findtext("events").split()
        return sample(r.get("length").split("@")[1]),[(sample(t),float(v)) for t,v in zip(vals[::2],vals[1::2])]

    before=state(stock/"stock-follow-before.ardour")
    assert len(before[1])==8 and before==state(stock/"stock-follow-undo.ardour")
    at,pan=state(stock/"stock-follow-after.ardour")
    assert len(pan)==6
    found=0
    for path in gpui.glob("dawlab-*/Studio/Studio.ardour"):
        pair=state(path)
        if pair is None:
            continue
        dest,points=pair
        assert abs(dest-at)<=5 and len(points)==len(pan)
        for i,((x,v),(y,w)) in enumerate(zip(pan,points)):
            assert y-x==(dest-at if i in (3,4) else 0) and abs(w-v)<1e-7,(x,y,v,w)
        found+=1
        print("PASS",path.parent.parent.name,"pan positions relative to drop and six values, drop delta",dest-at,"samples")
    assert found>=2

    def trace(path,offset):
        with Image.open(path) as raw:
            image=raw.convert("RGB")
            def green(x,y):
                r,g,b=image.getpixel((x,y+offset))
                return g-max(r,b)
            result={}
            for x in range(703,1940):
                if any(abs(x-k)<13 for k in (904,1128,1140,1252,1474,1572,1580,1660,1684,1798)):
                    continue
                y=max(range(681,774),key=lambda y:green(x,y))
                if green(x,y)>65:
                    result[x]=y
            return result
    for step in ("before","after","undo"):
        a=trace(stock/("stock-follow-"+step+".png"),0)
        # Different ruler choices and master height. Align the two pan rows.
        b=trace(gpui/("follow-"+step+".png"),-10)
        xs=a.keys()&b.keys()
        errors=[abs(a[x]-b[x]) for x in xs]
        assert len(xs)>=820 and max(errors)<=1,(step,len(xs),max(errors,default=0))
        print("PASS",step,len(xs),"pan columns, worst difference",max(errors),"device pixels")


def compare_pins(stock, gpui):
    import xml.etree.ElementTree as ET

    def wiring(path):
        root=ET.parse(path)
        fx=root.find("./Routes/Route[@name='Ника']/Processor[@unique-id='urn:ardour:a-comp']")
        if fx.get("count")!="2":
            return None
        assert fx.get("custom")=="1"
        side=fx.find("Processor[@type='sidechain']/IO/Port")
        route=root.find("./Routes/Route[@name='Ян']")
        send=route.find("Processor[@type='send'][@selfdestruct='1']")
        assert list(route).index(send)<list(route).index(route.find("Processor[@type='amp']"))
        out=send.find("IO/Port")
        assert out.find("Connection").get("other")==side.get("name")
        assert side.find("Connection").get("other")==out.get("name")
        return {node.tag:[(e.get("type"),e.get("from"),e.get("to")) for e in node]
                for node in fx if "Map" in node.tag}

    ref=wiring(stock/"stock-pins-patch.ardour")
    assert len(ref)==5 and ref["InputMap-1"]==[("audio","0","0"),("audio","1","1")]
    count=0
    for path in gpui.glob("dawlab-*/Studio/Studio.ardour"):
        maps=wiring(path)
        if maps is not None:
            assert maps==ref
            count+=1
            print("PASS",path.parent.parent.name,"five pin maps, manual count, pre-fader send and its destination")
    assert count>=2

    # Compare centers of drawn ports, not merely the underlying graph.
    for path,top in [(stock/"stock-pins-sidewire.png",0),(gpui/"pins-sidewire.png",56)]:
        with Image.open(path) as raw:
            image=raw.convert("RGB")
            def check(x,y,sc=False):
                def match(x,y):
                    r,g,b=image.getpixel((x,y+top))
                    return b>g>r+15 if sc else g>r+20 and g>b+38
                assert any(match(x+u,y+v) for u in (-2,0,2) for v in (-2,0,2)),(x,y,path)
            for x,y in [(1094,74),(1018,164),(1034,236),(1136,164),(1154,236),(1094,326)]:
                check(x,y)
            for x,y in [(1052,164),(1170,164)]:
                check(x,y,True)
    print("PASS eight pin centers on the two-instance graph")


def compare_waves(stock, gpui):
    """Desktop at 200%, 240 samples per physical column, unscaled Studio."""
    import xml.etree.ElementTree as ET
    def profile(path, center):
        with Image.open(path) as raw:
            image=raw.convert("RGB")
        observed={}
        for x in range(1088,1868):
            # Interior pigment excludes the red playhead, outlines, labels
            # and anti-aliased edges. Count both tips of common solid runs.
            run=[y for y in range(-42,45) if image.getpixel((x,center+y))==(176,137,134)]
            if len(run)>3:
                observed[x]=(min(run),max(run))
        for x in (1093,1303):
            for y in (-68,69):
                r,g,b=image.getpixel((x,center+y))
                assert r==g==b and r>140,(path,x,y,r,g,b)
        return observed
    a=profile(stock/"stock-waves-enter.png",600)
    b=profile(gpui/"waves-enter.png",590)
    count=near=0
    for start,end in ((1088,1198),(1198,1308),(1328,1598),(1598,1868)):
        errors=[abs(p-q) for x in a.keys() & b.keys() if start<=x<end
                for p,q in zip(a[x],b[x])]
        assert len(errors)>1.3*(end-start) and max(errors)<=2,(start,len(errors),max(errors))
        count+=len(errors)
        near+=sum(e<=1 for e in errors)
    print("PASS four corner grips,",near,"of",count,"solid tips within 1 px, remainder within 2 px")
    def pair(file):
        c=ET.parse(file).find('.//Playlists/Playlist/Region[@name="Ника · 01"]')
        length,start=(int(i)/5880 for i in c.get('length')[1:].split('@a'))
        if start!=117600:return None
        values=[]
        for key in ("FadeIn","InverseFadeIn","FadeOut","InverseFadeOut"):
            rows=c.find(key+"//events").text.strip().splitlines()
            assert len(rows)==33
            values.extend((float(t[1:])/5880,float(v)) for t,v in (row.split() for row in rows))
        return length,values
    ref_length,ref=pair(stock/"stock-waves-xout.ardour")
    checked=0
    for path in gpui.glob("dawlab-*/Studio/Studio.ardour"):
        target=pair(path)
        if not target:continue
        length,values=target
        assert abs(length-ref_length)<=5 and length==52800
        assert length-values[-1][0]==ref_length-ref[-1][0]==32401
        assert all(abs(t-s)<=5 and abs(p-q)<1e-10
                   for (t,p),(s,q) in zip(ref,values,strict=True))
        checked+=1
    assert checked>=2
    print("PASS",checked,"copies of",len(ref),"native fade knots, both inner anchors unchanged")


def wave_data(path):
    import struct
    wav=path.read_bytes()
    assert wav[:4]==b"RIFF" and wav[8:12]==b"WAVE"
    i=12
    while i+8<=len(wav):
        name,n=struct.unpack_from("<4sI",wav,i)
        if name==b"data":
            assert i+8+n<=len(wav)
            return wav[i+8:i+8+n]
        i+=8+n+(n&1)
    raise AssertionError(path)


def compare_timefx(stock, gpui):
    """Match the four new mono sources against Studio's stock renders."""
    import struct
    import xml.etree.ElementTree as ET
    samples = wave_data
    def region(path):
        root=ET.parse(path)
        r=next(c for c in root.findall(".//Playlists/Playlist/Region")
               if c.get("name","").startswith("Ника · 01"))
        return tuple(r.get(k) for k in ("name","start","length","stretch","shift","ancestral-start",
                                          "ancestral-length","scale-amplitude"))
    target=region(stock/"stock-fxreg-stretch.ardour")
    checked=0
    for copy in gpui.glob("dawlab-*/Studio/Studio.ardour"):
        folder=copy.parent/"interchange/Studio/audiofiles"
        if not (folder/"Etude-2.wav").exists():continue
        assert region(copy)==target,(region(copy),target)
        for i,k in enumerate(("reverse","pitch","stretch","left"),2):
            expected=samples(stock/f"stock-fxreg-{k}.wav")
            actual=samples(folder/f"Etude-{i}.wav")
            assert len(actual)==len(expected) and len(actual) in (52800*4,66000*4)
            if k in ("reverse","pitch"):
                assert actual==expected,(copy,k)
                print("PASS",k,len(actual)//4,"identical samples",copy.parent.parent.name)
            else:
                # The installed GTK and the local native library are different
                # builds. Verify both repeatability in each build and absolute
                # per-sample differences across builds (no lag compensation).
                if k=="stretch":
                    reference_pair,render_pair=expected,actual
                else:
                    assert actual==render_pair and expected==reference_pair
                errors=[abs(a[0]-b[0]) for a,b in zip(struct.iter_unpack("<f",actual),
                                                       struct.iter_unpack("<f",expected))]
                peak=max(errors)
                rms=(sum(e*e for e in errors)/len(errors))**.5
                assert peak<3e-5 and rms<2.5e-6,(copy,k,peak,rms)
                print("PASS",k,len(errors),"samples, peak",peak,"RMS",rms)
        checked+=1
    assert checked>=2


def compare_switches(reference, gpui):
    import xml.etree.ElementTree as ET

    def lamps(path, offset):
        with Image.open(path) as raw:
            rgb = raw.convert("RGB").load()
        for x in range(586, 1900, 220):
            for solo, x0 in enumerate((x, x + 108)):
                count = 0
                for u in range(x0, x0 + 103):
                    for v in range(1260 + offset, 1300 + offset):
                        r, g, b = rgb[u, v]
                        count += (g > max(r, b) + 45 if solo else min(r, g) > 120 and b < 90)
                yield "x" if count > 1600 else "o" if count > 320 else "."

    for name, pattern in (("solo", "...xo.o.o.o."), ("exclusive", "..o..xo.o.o."), ("muteall", "x." * 6)):
        shot = f"switch-{name}.png"
        native = "".join(lamps(reference / ("stock-" + shot), 0))
        port = "".join(lamps(gpui / shot, 56))
        assert native == port == pattern, (name, native, port)
        print("PASS", name, "12 mute/solo lamps", port)

    def flags(path):
        routes = {r.get("name"): r for r in ET.parse(path).findall("Routes/Route")}
        return (routes["Ника"].find("MuteMaster").get("mute-point"),
                routes["Ника"].find("Controllable[@name='solo-iso']").get("solo-isolated"),
                routes["Этюд"].find("Controllable[@name='solo']").get("self-solo"))

    expected = flags(reference / "stock-switch-exclusive.ardour")
    assert expected == ("PreFader,PostFader,Listen,Main,SurroundSend", "1", "1")
    assert sum(flags(f) == expected for f in gpui.glob("dawlab-*/Studio/Studio.ardour")) >= 2
    print("PASS mute destination mask, solo isolation and self-solo after reopening")


def compare_monitoring(reference, gpui):
    import xml.etree.ElementTree as ET

    def lamps(path, offset):
        with Image.open(path) as raw:
            rgb = raw.convert("RGB").load()
        for x in range(694, 2010, 220):
            for y in (1131, 1175):
                lit = []
                for u in range(x, x + 104):
                    for v in range(y, y + 40):
                        r, g, b = rgb[u, v + offset]
                        if r > 120 and g > 60 and r - g > 36 and b < 55:
                            lit.append(u)
                level = "x" if len(lit) > 1600 else "o" if len(lit) > 320 else "."
                if level != ".":
                    assert abs((min(lit) + max(lit)) / 2 - x - 52) <= 2, (path, x)
                yield level

    for name, first in (("base", ".o"), ("input", "x."), ("both", "xx"), ("disk", ".x"), ("all", ".x")):
        shot = f"monitor-{name}.png"
        native = "".join(lamps(reference / ("stock-" + shot), 0))
        port = "".join(lamps(gpui / shot, 56))
        expected = ".x" * 6 if name == "all" else first + ".o" * 4 + "oo"
        assert native == port == expected, (name, native, port)
        print("PASS", name, "12 monitor lamps", port)

    def flags(path):
        routes = {r.get("name"): r for r in ET.parse(path).findall("Routes/Route")}
        return [routes[name].find("Controllable[@name='monitor']").get("value")
                for name in ("Ника", "Ян")]

    expected = flags(reference / "stock-monitor-pair.ardour")
    assert expected == ["2", "1"]
    assert sum(flags(f) == expected for f in gpui.glob("dawlab-*/Studio/Studio.ardour")) >= 2
    print("PASS input/disk bits after reopening")


def compare_browser(reference, gpui):
    import json
    import xml.etree.ElementTree as ET

    def selection(path, offset):
        with Image.open(path) as raw:
            rgb = raw.convert("RGB").load()
        cols = []
        for y in range(255, 1040):
            r, g, b = rgb[3732, y + offset]
            if 60 < r < 98 and 120 < g < 166 and 152 < b < 180:
                cols.append(y)
        return min(cols), max(cols)

    for name in ("regions", "second"):
        a = selection(reference / f"stock-browser-{name}.png", 0)
        b = selection(gpui / f"browser-{name}.png", 56)
        assert abs(a[0]-b[0]) <= 1 and abs(a[1]-b[1]) <= 1, (a, b)
        print("PASS list row", name, a, b)

    stock = ET.parse(reference / "stock-browser-drop.ardour")
    r, = stock.findall("Playlists/Playlist/Region[@name='Ника · 02.1']")
    length, start = [int(x[1:]) for x in r.get("length").split("@")]
    actual = json.loads((gpui/"browser-drop.json").read_text())
    for k, ticks in [("length", length), ("start", start), ("offset", int(r.get("start")[1:]))]:
        assert actual[k]*5880 == ticks, (k, actual[k], ticks)
    assert abs(actual["gain"]-float(r.get("scale-amplitude"))) < 1e-8
    assert actual["sources"] == [r.get("source-0")]
    assert actual["name"] == r.get("name")
    print("PASS drag from regions, exact placement, length, source position, gain and name")


def compare_bounce(reference, gpui):
    import array
    import xml.etree.ElementTree as ET
    renders = list(gpui.glob("dawlab-*/Studio/interchange/Studio/audiofiles"))
    copies = [d for d in renders if (d/"Ника - print.wav").is_file()]
    assert len(copies) == 2, copies
    dry = wave_data(reference/"stock-bounce-take.wav")
    for mode, name in (("after", "take"), ("fx", "fx"), ("print", "print")):
        path = reference/f"stock-bounce-{mode}.ardour"
        region = ET.parse(path).find(f"Playlists/Playlist/Region[@name='{name}']")
        assert region.get("length") == "a1453536000@a578592000"
        expected = wave_data(reference/f"stock-bounce-{name}.wav")
        assert len(expected) == 247200 * 4
        for folder in copies:
            actual = wave_data(folder/f"Ника - {name}.wav")
            assert actual == expected, (name, folder)
        print("PASS", name, "247200 samples identical to Ardour in both copies")
    diff = max(abs(a-b) for a,b in zip(array.array("f",dry),array.array("f",expected)))
    assert diff > .08, diff
    for folder in copies:
        assert wave_data(folder/"Ника - drygain.wav") == dry
    print("PASS dry ignores fader, processed peak difference",diff)


def compare_cycle(reference, gpui):
    import xml.etree.ElementTree as ET
    def ranges(path):
        result = {}
        for m in ET.parse(path).findall("Locations/Location"):
            if m.get("flags") in ("IsAutoLoop","IsAutoPunch"):
                result[m.get("flags")] = tuple(m.get(k) for k in ("name","start","end","locked"))
        return result
    expected = ranges(reference/"stock-cycle-punch.ardour")
    assert len(expected) == 2, expected
    copies = [ranges(p) for p in gpui.glob("dawlab-*/Studio/Studio.ardour") if ranges(p)]
    assert copies == [expected, expected], copies
    print("PASS both copies, loop and punch",expected)
    def lights(path, offset):
        with Image.open(path) as a:
            return [g-r > 48 and g-b > 48 for r,g,b in (a.getpixel((x,54+offset))[:3] for x in (191,238,281,326))]
    for state in ("set","play","once","stop"):
        name = f"cycle-{state}.png"
        native = lights(reference/("stock-"+name),0)
        actual = lights(gpui/name,56)
        assert any(native) and native == actual, (name,native,actual)
    print("PASS four transport lamps in all four snapshots")
    for mode,color in (("set",(46,65,230)),("punch",(124,58,58))):
        name = f"cycle-{mode}.png"
        def edges(path,y):
            with Image.open(path) as pic:
                xs = [x for x in range(940,2178) if pic.getpixel((x,y))[:3] == color
                      and any(pic.getpixel((x+dx,y))[:3]==color for dx in (-1,1))]
            return min(xs),max(xs)
        x = edges(reference/("stock-"+name),325)
        y = edges(gpui/name,348)
        assert max(abs(a-b) for a,b in zip(x,y)) <= 1, (name,x,y)
        print("PASS native flag colour and bounds",mode,x,y)


def compare_punch(reference, gpui):
    import xml.etree.ElementTree as ET
    def geometry(path):
        tree = ET.parse(path)
        keys = ["punch-in", "punch-out"]
        flags = [tree.find(f"Config/Option[@name='{k}']").get("value") for k in keys]
        return flags, {r.get("length") for r in tree.findall("Playlists/Playlist/Region")
                       if r.get("name","").startswith("Take") and "Ника" in r.get("name","")}
    flags, native = geometry(reference/"stock-punch-after.ardour")
    assert flags == ["1","1"] and native == {"a1453536000@a578592000"}
    copies = [geometry(p) for p in gpui.glob("dawlab-*/Studio/Studio.ardour") if geometry(p)[1]]
    assert len(copies)==2, copies
    for status, takes in copies:
        assert status == flags and native.issubset(takes), (status,takes)
    print("PASS native take start, length and punch flags in both copies")
    for mode in ("both","start"):
        def lamps(path, offset):
            with Image.open(path) as a:
                return [sum(r-g>60 for r,g,b in (a.getpixel((x,83+offset))[:3] for x in range(left,left+80)))>40
                        for left in (516,624)]
        def band(path,y):
            with Image.open(path) as a:
                xs=[x for x in range(790,2530) if a.getpixel((x,y))[0] - a.getpixel((x,y))[1] > 28]
            return min(xs),max(xs)
        before,after = reference/f"stock-punch-{mode}.png", gpui/f"punch-{mode}.png"
        assert lamps(before,0)==lamps(after,56)==[True, mode=="both"],mode
        a,b = band(before,458),band(after,451)
        assert all(abs(l-r)<=1 for l,r in zip(a,b)),(a,b)
        print("PASS punch",mode,"lamps and timeline shading",a,b)


def compare_laps(reference, gpui):
    import xml.etree.ElementTree as ET
    def layout(path):
        tree = ET.parse(path)
        regions = [r for r in tree.findall("Playlists/Playlist/Region")
                   if r.get("name","").startswith("Take") and "Ника" in r.get("name","")]
        if not regions: return []
        assert len({r.get("source-0") for r in regions}) == 1
        data = []
        for r in sorted(regions,key=lambda r:int(r.get("layering-index"))):
            length, pos = r.get("length").split("@")
            samples = [int(x[1:]) for x in (pos, r.get("start"), length)]
            assert all(x%5880==0 for x in samples)
            data.append(tuple(x//5880 for x in samples)+(r.get("opaque"), r.get("muted")))
        return data
    expected = layout(reference/"stock-laps-after.ardour")
    assert len(expected)==5
    results = [v for path in gpui.glob("dawlab-*/Studio/Studio.ardour") if (v:=layout(path))]
    assert len(results)==2 and results[0]==results[1],results
    actual=results[0]
    assert len(actual)==5 and actual[:4]==expected[:4],(actual,expected)
    assert actual[-1][:2]==expected[-1][:2] and actual[-1][3:]==expected[-1][3:]
    assert 0<actual[-1][2]<48000 and 0<expected[-1][2]<48000
    print("PASS one source, 4 full loops, fifth offsets identical, manually stopped tails",expected[-1][2],actual[-1][2])


def compare_trace(_reference, gpui):
    """Use the disk file itself as an independent truth for the live picture."""
    from array import array
    from math import sqrt
    wav,=gpui.glob("dawlab-*/Studio/interchange/Studio/audiofiles/Take*_Ника-*.wav")
    second,=gpui.glob("dawlab-*/Studio/interchange/Studio/audiofiles/Take-1.wav")
    stalled=array("f",wave_data(second))
    assert len(stalled)>320000
    # 250 ms windows across the part of the virtual input recorded while
    # the client was suspended. No skipped or zero-filled preview gap on disk.
    levels=[max(map(abs,stalled[t:t+12000])) for t in range(120000,312000,12000)]
    assert min(levels)>.001,levels
    print("PASS non-silent disk recording throughout UI stall",len(stalled),min(levels))
    samples=array("f",wave_data(wav))
    assert len(samples)>96000
    with Image.open(gpui/"trace-live.png") as image:
        pixels=image.convert("RGB").load()
    def y(v):return round(139*(1-min(1,max(-1,4*v))))
    # The renderer anti-aliases a connecting line when adjacent columns
    # do not intersect. Exclude only the line's footprint (±2 physical px).
    links=set()
    last=None
    for i in range(403):
        f=samples[240*i:240*(i+1)]
        hi,lo=y(max(f)),y(min(f))
        if last:
            a,b=last
            if b+1<hi or a>lo+1:
                u,v=(b,hi) if b+1<hi else (lo,a)
                for col in range(i-2,i+2):
                    links.update((col,j) for j in range(u-2,v+3))
        last=hi,lo
    terminals=rms_edges=0
    for i in range(400):
        # 48 kHz at 240 samples/device pixel, clip starts at frame 120000.
        frame=samples[240*i:240*(i+1)]
        x=1128+i
        top,bottom=y(max(frame)),y(min(frame))
        if bottom-top<=2:continue
        row=[pixels[x,516+j] for j in range(279)]
        for j in (top,bottom):
            if j==139 or (i,j) in links:continue  # centre line or connecting line
            assert row[j]==(16,16,16),(x,top,bottom,j,row[j])
            terminals+=1
        rms=sqrt(sum(v*v for v in frame)/240)
        a,b=max(top+1,y(rms)),min(bottom-1,y(-rms))
        for j in range(top+1,bottom):
            if j==139 or (i,j) in links:continue
            expected=(247,222,206) if a<=j<=b else (242,204,188)
            assert row[j]==expected,(x,j,a,b,row[j],expected)
            rms_edges+=1
    assert terminals>400 and rms_edges>4000,(terminals,rms_edges)
    print("PASS 96000 source samples, exact signed terminals",terminals,"and RMS / envelope pixels",rms_edges)


def compare_onsets(reference,gpui):
    import xml.etree.ElementTree as ET
    def pieces(path):
        regions=ET.parse(path).findall("Playlists/Playlist/Region")
        result=[]
        for r in regions:
            if not r.get("name","").startswith("Ника · 02"):continue
            duration,position=r.get("length").split("@")
            samples=[int(v[1:]) for v in (position,duration,r.get("start"))]
            assert all(i%5880==0 for i in samples)
            result.append(tuple(i//5880 for i in samples))
        return sorted(result)
    def marks(path,y,color):
        with Image.open(path) as raw:
            p=raw.convert("RGB").load()
            # A note onset at the exact region start is displayed in GTK, but
            # never creates a piece. Compare only strictly interior cuts.
            return [x for x in range(1329,1868) if p[x,y]==color]
    for name in ("scan","note","next"):
        stock=reference/f"stock-onset-{name}.png"
        ui=gpui/f"onset-{name}.png"
        red=(241,0,0)
        a=marks(stock,625,red if name=="next" else (108,108,108))
        b=marks(ui,615,red if name=="next" else (246,163,127))
        if name=="next":
            assert a==b==[1377],(a,b)
        else:
            title="split" if name=="scan" else "notes"
            expected=pieces(reference/f"stock-onset-{title}.ardour")
            assert len(a)==len(b)==len(expected)-1,(a,b,expected)
            assert all(abs(x-y)<=1 and abs(x-(628+z[0]/240))<=1 for x,y,z in zip(a,b,expected[1:])),(a,b,expected)
            if name=="scan":
                saved=[rows for file in gpui.glob("dawlab-*/Studio/Studio.ardour") if len(rows:=pieces(file))>1]
                assert saved==[expected,expected],saved
        print("PASS",name,"columns",len(a),"maximum delta",max(abs(x-y) for x,y in zip(a,b)))


def compare_nudge(reference,gpui):
    import xml.etree.ElementTree as ET
    def region(path):
        n=next(r for r in ET.parse(path).findall("Playlists/Playlist/Region") if r.get("name")=="Ника · 01")
        dur,pos=n.get("length").split("@")
        return tuple(int(f[1:]) for f in (pos,dur,n.get("start")))
    actual=region(reference/"stock-nudge-after.ardour")
    expected=tuple(t*5880 for t in (350400,52800,110400))
    assert actual==expected,actual
    assert [region(f) for f in gpui.glob("dawlab-*/Studio/Studio.ardour")].count(expected)==2
    for case in ("edge","samples"):
        for p,y in [(reference/f"stock-nudge-{case}.png",610),(gpui/f"nudge-{case}.png",600)]:
            with Image.open(p) as im:
                rgb=im.convert("RGB").load()
                heads=[x for x in range(1250,1360) if rgb[x,y]==(241,0,0)]
                assert heads==[1308],(case,p,heads)
    print("PASS 240000-sample nudge, exact positions and source offset in both copies, last sample at column 1308")


def compare_properties(reference, gpui):
    import xml.etree.ElementTree as ET

    def shape(path):
        regions = [r for r in ET.parse(path).findall("Playlists/Playlist/Region")
                   if r.get("name") == "Ника · 02"]
        assert len(regions) == 1, (path, len(regions))
        r = regions[0]
        # Audio time in superclocks. Length also contains the absolute position.
        return (r.get("length"), r.get("start"), r.get("opaque"), r.get("muted"),
                r.get("fade-before-fx"), float(r.get("scale-amplitude")))

    expected = shape(reference / "stock-property-after.ardour")
    assert expected == ("a762048000@a987840000", "a987840000", "1", "0", "0",
                        -0.50118720531463623), expected
    copies = [shape(p) for p in gpui.glob("dawlab-*/Studio/Studio.ardour")]
    assert len(copies) == 3 and copies.count(expected) == 2, copies
    assert sum(c[-1] == .32 for c in copies) == 1, copies
    print("Both edited sessions match Ardour 9.8 exactly. Original gain intact.", expected)


def compare_menus(reference, gpui):
    def highlight(path, dy):
        with Image.open(path) as raw:
            assert raw.width == 3840
            rgb = raw.convert("RGB")
        def blue(x, y):
            r,g,b = rgb.getpixel((x,y+dy))
            return b-r>44 and g-r>45
        xs=[x for x in range(2620,3052) if blue(x,602)]
        ys=[y for y in range(570,630) if blue(2800,y)]
        return min(xs),max(xs),min(ys),max(ys)
    gtk=highlight(reference/"stock-menunested.png",0)
    live=highlight(gpui/"menunested.png",-10)
    error=max(abs(a-b) for a,b in zip(gtk,live))
    assert error <= 4, (gtk,live)
    print("Selected context row bounds at 200%",gtk,live,"maximum pixel difference",error)


def compare_linked(reference, gpui):
    import json
    import xml.etree.ElementTree as ET

    def shape(r):
        length, start = r.get("length").split("@")
        def frame(t):
            assert t.startswith("a") and int(t[1:])%5880==0, t
            return int(t[1:])//5880
        return [frame(start),frame(length),frame(r.get("start")),int(r.get("rgroup"))]

    def normalized(items):
        # IDs are allocated from the session counter. Preserve relationships
        # and both ungrouped states even when the counter starts elsewhere.
        ids={}
        out=[]
        for p,n,offset,g in items:
            assert g == 1 or (g > 1 and g%2 == 1)
            out.append((p,n,offset,1 if g==1 else ids.setdefault(g,2+len(ids))))
        return out

    for suffix in ("set","select","move","copy","off"):
        tree=ET.parse(reference/("stock-link-"+suffix+".ardour"))
        expected=sorted(shape(r) for r in tree.findall("Playlists/Playlist/Region")
                        if r.get("name").startswith(("Ника · 01","Ян · 01")))
        actual=json.loads((gpui/("link-"+suffix+".json")).read_text())
        assert len(expected)==(4 if suffix=="copy" else 2)
        assert normalized(expected)==normalized(actual), (suffix,expected,actual)
        print(suffix, "equivalent membership and positions", actual)


def compare_cliplevel(reference,gpui):
    import json
    import xml.etree.ElementTree as ET
    for step in ("unity","on","flat"):
        expected=ET.parse(reference/("stock-levels-"+step+".ardour"))
        ref={r.get("name"):r for r in expected.findall("Playlists/Playlist/Region")}
        actual=json.loads((gpui/("levels-"+step+".json")).read_text())
        assert len(actual)==2
        for name,(gain,active,points) in zip(("Ника · 01","Ян · 01"),actual):
            r=ref[name]
            assert gain==float(r.get("scale-amplitude"))==1
            assert active==(r.get("envelope-active")=="1")== (step!="unity")
            if step=="flat":
                n=int(r.get("length").split("@")[0][1:])//5880
                assert r.find("Envelope").get("default")=="yes"
                assert points==[[0,1.],[n,1.]],points
        print(step,"both region gains, active flags and reset endpoints match")


def compare_crop(reference,gpui):
    import json
    import xml.etree.ElementTree as ET
    for step in ("front","back","previous","next"):
        tree=ET.parse(reference/("stock-crop-"+step+".ardour"))
        r,=[r for r in tree.findall("Playlists/Playlist/Region") if r.get("name")=="Ника · 02"]
        length,pos=r.get("length").split("@")
        def samples(t):
            assert t.startswith("a") and int(t[1:])%5880==0
            return int(t[1:])//5880
        expected=[samples(x) for x in (pos,length,r.get("start"))]
        actual=json.loads((gpui/("crop-"+step+".json")).read_text())
        assert actual==expected,(step,expected,actual)
        print(step,"exact position, length and source offset",actual)


if __name__ == "__main__":
    if sys.argv[1] == "--crop":
        compare_crop(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--cliplevel":
        compare_cliplevel(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--linked":
        compare_linked(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--menus":
        compare_menus(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--properties":
        compare_properties(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--nudge":
        compare_nudge(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--onsets":
        compare_onsets(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--trace":
        compare_trace(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--laps":
        compare_laps(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--punch":
        compare_punch(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--cycle":
        compare_cycle(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--bounce":
        compare_bounce(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--browser":
        compare_browser(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--monitoring":
        compare_monitoring(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--switches":
        compare_switches(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--timefx":
        compare_timefx(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--waves":
        compare_waves(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--splice":
        compare_splice(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--strokes":
        compare_strokes(*map(Path,sys.argv[2:]))
    elif sys.argv[1] == "--follows":
        compare_follow(*map(Path, sys.argv[2:]))
    elif sys.argv[1] == "--pins":
        compare_pins(*map(Path, sys.argv[2:]))
    elif sys.argv[1] == "--silence":
        compare_silence(*map(Path, sys.argv[2:]))
    elif sys.argv[1] == "--repeat":
        compare_repeat(*map(Path, sys.argv[2:]))
    elif sys.argv[1] == "--edges":
        compare_edges(*map(Path, sys.argv[2:]))
    elif sys.argv[1] == "--groups":
        compare_groups(*map(Path, sys.argv[2:]))
    elif sys.argv[1] == "--order":
        compare_order(*map(Path, sys.argv[2:]))
    elif sys.argv[1] == "--mixes":
        compare_mixes(*map(Path, sys.argv[2:]))
    elif sys.argv[1] == "--layers":
        compare_layers(*map(Path, sys.argv[2:]))
    elif sys.argv[1] == "--ripple":
        compare_ripple(*map(Path, sys.argv[2:]))
    elif sys.argv[1] == "--objects":
        compare_objects(*map(Path, sys.argv[2:]))
    else:
        compare(*map(Path, sys.argv[1:]))
