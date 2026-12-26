# SPDX-License-Identifier: GPL-3.0-or-later
"""Read the closed, mono, synthetic subset of Ardour 7003. No engine or media access."""
from collections import defaultdict
from graphlib import TopologicalSorter
import re
import xml.etree.ElementTree as ET


def check(ok, message):
    if not ok:
        raise ValueError(message)


def node(element, tag, attributes, children=()):
    check(element.tag == tag and set(element.attrib) == set(attributes.split())
          and all(child.tag in children for child in element)
          and not (element.text or "").strip() and not (element.tail or "").strip(),
          f"Не поддерживается структура {element.tag} в {tag}")
    return element.attrib


def one(parent, tag):
    items = parent.findall(tag)
    check(len(items) == 1, f"Нужен один узел {tag}")
    return items[0]


def parse(raw, uuid, rate, registry):
    # Decode before checking declarations. Do not accept entities or other encodings.
    xml = raw.decode("utf-8")
    check("<!" not in xml and "<?" not in xml and "\0" not in xml, "Недопустимая декларация XML")
    root = ET.fromstring(xml)
    meta = node(root, "Session", "version uuid sample-rate name", {"Routes"})
    check(meta["version"] == "7003" and meta["uuid"] == uuid and meta["sample-rate"] == str(rate),
          "Другая сессия или частота")
    routes = one(root, "Routes")
    node(routes, "Routes", "", {"Route"})
    check(1 <= len(routes) <= 256, "Нужно 1–256 маршрутов")
    ids, ports, groups, owners = set(), {}, {}, defaultdict(set)
    protected = defaultdict(set)
    master = None

    def unique(element):
        key = element.get("id")
        check(re.fullmatch("[1-9][0-9]{0,18}", key) and key not in ids, "Неоднозначный ID объекта")
        ids.add(key)
        return key

    def port(io, route, side=None):
        direction = node(io, "IO", "direction", {"Port"})["direction"]
        check(direction in ("Input", "Output") and (side is None or direction == "Input"),
              "Некорректное направление порта")
        p = one(io, "Port")
        info = node(p, "Port", "type name direction", {"Connection"})
        name = info["name"]
        check(name and name not in ports and info["direction"] == direction and info["type"] == "audio",
              "Дублированный или неподдерживаемый порт")
        links = [node(c, "Connection", "other")["other"] for c in p]
        check(len(links) == len(set(links)) and (side is None or links), "Повтор связи или пустой sidechain")
        ports[name] = (route, direction, side, set(links))
        return direction

    for route in routes:
        attrs = node(route, "Route", "id name active default-type",
                     {"PresentationInfo", "Controllable", "IO", "Processor"})
        rid = unique(route)
        check(attrs["active"] == "1" and attrs["default-type"] == "audio", "Нужен активный аудиомаршрут")
        flags = node(one(route, "PresentationInfo"), "PresentationInfo", "flags")["flags"]
        check(flags in ("AudioTrack,OrderSet", "AudioBus,OrderSet", "MasterOut,OrderSet"),
              "Неизвестный тип маршрута")
        if flags == "MasterOut,OrderSet":
            check(master is None, "Повтор мастер-шины")
            master = rid
            protected[rid].add("мастер-шина")
        controls = [node(c, "Controllable", "name value") for c in route.findall("Controllable")]
        expected = ["monitor", "rec-enable"] if flags == "AudioTrack,OrderSet" else []
        check(sorted(c["name"] for c in controls) == expected and all(c["value"] == "0" for c in controls),
              f"Запись, мониторинг или неизвестное состояние на маршруте {rid}")
        check(sorted(port(io, rid) for io in route.findall("IO")) == ["Input", "Output"],
              "Нужны моно вход и выход")
        blocks = [[]]
        groups[rid] = dict(name=attrs["name"], blocks=blocks)
        processors = route.findall("Processor")
        kinds = [proc.get("type") for proc in processors]
        check(kinds.count("main-outs") == 1 and kinds[-1] == "main-outs", "Нужен один конечный выход")
        for proc in processors:
            kind = proc.get("type")
            if kind in ("amp", "meter", "trim", "polarity", "diskreader", "diskwriter", "main-outs"):
                node(proc, "Processor", "id type active")
                unique(proc)
                check(proc.get("active") == "1", "Неактивный встроенный процессор")
                blocks.append([])
                continue
            spec = node(proc, "Processor", "id active type unique-id count custom name", {"Processor"})
            pid = unique(proc)
            check(kind in ("lxvst", "vst3") and spec["count"] == spec["active"] == "1"
                  and spec["custom"] == "0", f"Обход, реплика или неизвестная разводка у {pid}")
            path = registry.get((kind, spec["unique-id"]))
            check(path is not None, f"Нет точного соответствия UID у {pid}")
            owners[path].add(rid)
            blocks[-1].append(dict(id=pid, name=spec["name"], module=path))
            if len(proc):
                sc = one(proc, "Processor")
                node(sc, "Processor", "id type active", {"IO"})
                unique(sc)
                check(sc.get("type") == "sidechain" and sc.get("active") == "1", "Неизвестный вложенный процессор")
                port(one(sc, "IO"), rid, pid)
    check(master is not None, "Нет мастер-шины")
    edges = []
    dag = TopologicalSorter()
    for rid in groups:
        dag.add(rid)
    for name, (rid, direction, side, links) in ports.items():
        if side is None and direction == "Output":
            check((rid == master) == (not links), "Оборванный выход или обратная связь мастера")
        if len(links) > 1:
            protected[rid].add("суммирование" if direction == "Input" else "разветвление")
        for peer in sorted(links):
            check(peer in ports, "Неизвестный или внешний порт")
            other, orientation, detector, reciprocal = ports[peer]
            check(direction != orientation and name in reciprocal, "Нет обратного подтверждения соединения")
            if direction == "Output":
                dag.add(other, rid)
                edges.append(dict(source=rid, target=other, sidechain_slot=detector))
                if detector is not None:
                    protected[rid].add("источник sidechain")
                    protected[other].add("приёмник sidechain")
    tuple(dag.static_order())  # CycleError is a ValueError, including feedback via sidechains.
    return dict(routes=groups, owners=owners, edges=edges, protected=protected)
