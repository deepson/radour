#!/usr/bin/env python3
"""Static migration index for Ardour 9.8. No Lua evaluation, build or third-party packages."""
import argparse
import bisect
import collections
import hashlib
import json
from pathlib import Path
import re
import subprocess

DEFAULT = Path(__file__).resolve().parents[1] / 'docs' / 'ardour-inventory.json'
BINDINGS = ('libs/ardour/luabindings.cc', 'gtk2_ardour/luainstance.cc',
            'libs/ardour/luaproc.cc', 'luasession/luasession.cc')
CONFIG = {
    'libs/ardour/ardour/rc_configuration_vars.inc.h': 'ARDOUR.RCConfiguration',
    'libs/ardour/ardour/session_configuration_vars.inc.h': 'ARDOUR.SessionConfiguration',
    'gtk2_ardour/ui_config_vars.inc.h': 'ArdourUI.UIConfiguration',
}
SIGNALS = 'gtk2_ardour/luasignal_syms.inc.h'
EDITING = 'gtk2_ardour/editing_syms.inc.h'
MCP_SCHEMA = 'libs/surfaces/mcp_http/tools_json.inc'
MCP_SERVER = 'libs/surfaces/mcp_http/mcp_http_server.cc'
# Permit byte-for-byte regeneration from a release archive without the Git directory.
# This fingerprints only the input files, not unrelated parts of the source tree.
KNOWN_INPUTS = {
    '490b7a5dc6e426adb17988fb0a94698da2e128a0bcf2ebef368b9e5e895a372d':
        '22ed8656c2533e325322ff11831448e5123e0d4b',
}
# Hand-curated examples of semantic groupings. Never automatically expose the
# source callbacks, or assume a source name has the same argument semantics.
MAPPINGS = {
    'transport.play': ('Transport/Roll', 'ARDOUR.Session.request_roll',
                       'Transport/Stop', 'ARDOUR.Session.request_stop'),
    'transport.seek': ('ARDOUR.Session.request_locate',),
    'session.status': ('ARDOUR.Session.transport_sample', 'ARDOUR.Session.transport_rolling'),
    'edit.undo': ('{prefix}Editing/undo',),
    'edit.redo': ('{prefix}Editing/redo',),
    'automation.point.create': ('{prefix}Automation/create-point', '{prefix}Automation/create-point-with-guards'),
    'midi.selection.duplicate': ('{prefix}Notes/duplicate-selection',),
    'record.start': ('Transport/record-roll',),
    'project.save': ('Common/Save',),
    'project.snapshot': ('Main/QuickSnapshotStay',),
    'routing.list': ('ARDOUR.Session.get_routes',),
    'route.rename': ('ARDOUR.Route.set_name',),
    'route.sidechain.add': ('ARDOUR.Route.add_sidechain',),
    'region.rename': ('ARDOUR.Region.set_name',),
    'region.trim_to_loop': ('Region/trim-region-to-loop',),
    'region.strip_silence': ('Region/strip-region-silence',),
    'video.open': ('Main/OpenVideo',),
    'video.close': ('Main/CloseVideo',),
    'editor.selection.read': ('ArdourUI.EditingContext.get_selection',),
    'editor.follow.set': ('ArdourUI.Editor.set_follow_playhead',),
    'monitor.mono.set': ('Monitor Section/monitor-mono',),
    'export.selection': ('ArdourUI.Editor.export_selection',),
}
# Keep strings intact, blank out comments and disabled #if 0 branches while
# preserving original offsets. For unknown conditions retain both branches.
CPP = re.compile(r'''(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\\n])*'|//[^\n]*|/\*[\s\S]*?\*/)''')
ACTION = re.compile(r'\b(?:ActionManager::(?P<group>create_action_group|get_action_group|register_(?:toggle_|radio_)?action)'
                    r'|(?<!::)(?P<region>register_(?:toggle_)?region_action|(?:(?:toggle|radio)_)?reg_sens)'
                    r'|(?P<direct>\w+)->add\s*\(\s*Action::create)\s*\(')
BOUND = re.compile(r'\bgetGlobalNamespace\s*\(|\.\s*(?P<op>(?:begin|derive|add)\w+|endClass|endNamespace|registerArray)\s*(?:<[^;\n]*?>\s*)?\(\s*(?:"(?P<name>[^"]*)")?')
QUOTE = r'"((?:\\.|[^"\\])*)"'
LITERAL = re.compile(r'(?:X_\(\s*' + QUOTE + r'\s*\)|' + QUOTE + r')')
TYPE = re.compile(r'''(?:\[\s*["']type["']\s*\]|\btype)\s*=\s*["'](\w+)["']''')
NAME = re.compile(r'''(?:\[\s*["']name["']\s*\]|\bname)\s*=\s*(["'])(.*?)\1''')

def blank(text):
    return re.sub(r'[^\n]', ' ', text)


class Source:
    def __init__(self, path, text):
        self.path = path
        self.offsets = [0] + [m.end() for m in re.finditer('\n', text)]
        self.guards = []
        lines, stack, continuation = [], [], False
        for line in CPP.sub(lambda m: blank(m[0]) if m[0][0] == '/' else m[0], text).split('\n'):
            directive = re.match(r'\s*#\s*(\w+)\s*(.*?)\s*$', line)
            if directive:
                op, expr = directive.groups()
                if op in ('if', 'ifdef', 'ifndef'):
                    stack.append(expr if op == 'if' else op + ' ' + expr)
                elif op == 'else' and stack:
                    prev = stack.pop()
                    stack.append({'0': '1', '1': '0'}.get(prev, 'else(' + prev + ')'))
                elif op == 'elif' and stack:
                    stack[-1] = 'elif ' + expr
                elif op == 'endif' and stack:
                    stack.pop()
            self.guards.append([g for g in stack if g not in ('1', '0')])
            skip = directive or continuation or '0' in stack
            continuation = bool((directive or continuation) and line.endswith('\\'))
            lines.append(blank(line) if skip else line)
        self.code = '\n'.join(lines)

    def at(self, pos):
        n = bisect.bisect_right(self.offsets, pos)
        row = {'file': self.path, 'line': n}
        if self.guards[n - 1]:
            row['if'] = self.guards[n - 1]
        return row


def args(code, pos):
    """Split top-level arguments only, ignoring commas inside strings or calls."""
    depth, out, start = 0, [], pos
    for m in re.compile(r'''"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\\n])*'|[(),]''').finditer(code, pos):
        if m[0] == '(':
            depth += 1
        elif m[0] == ')' and depth:
            depth -= 1
        elif not depth and m[0] in (')', ','):
            out.append(' '.join(code[start:m.start()].split()))
            if m[0] == ')':
                return out
            start = m.end()
    raise ValueError(f'Unterminated call at byte {pos}')


def literal(value):
    m = LITERAL.fullmatch(value)
    return (m[1] or m[2]) if m else None


def actions(src):
    groups = {}
    for m in ACTION.finditer(src.code):
        call = m['group'] or m['region'] or 'add_direct'
        a = args(src.code, m.end())
        if m['direct']:
            a.insert(0, m['direct'])
        if call in ('create_action_group', 'get_action_group'):
            assign = re.search(r'(\w+)\s*=\s*$', src.code[max(m.start()-120, 0):m.start()])
            if assign:
                groups[assign[1]] = literal(a[-1]) or a[-1]
            continue
        if a[0] in ('group', 'action_group') and 'name' in a and a[-1] == 'slot':
            continue
        kind = call.removeprefix('register_')
        expr = a[2 if kind in ('radio_action', 'radio_reg_sens', 'region_action', 'toggle_region_action') else 1]
        name, group = literal(expr), groups.get(a[0])
        row = dict(src.at(m.start()), kind=kind, group=group, name=name)
        if name is None:
            row['name_expr'] = expr
        if group is None:
            row['group_expr'] = a[0]
        if group and ('+' in group or '(' in group):
            row['group_expr'] = group
            row['group'] = None
            prefix = re.fullmatch(r'prefix \+ X_\("(\w+)"\)', group)
            if prefix and name:
                row['path_template'] = '{prefix}' + prefix[1] + '/' + name
        row['has_slot_argument'] = not (kind == 'action' and len(a) == 3)
        if row['group'] and name:
            row['path'] = group + '/' + name
        yield row


def bindings(src):
    scope = []
    section = src.path.split('/')[-1].split('.')[0]
    sections = [(m.start(), m[1]) for m in re.finditer(
        r'^(LuaBindings::\w+|ARDOUR::Session::luabindings_session_rt)\s*\(', src.code, re.M)]
    for m in BOUND.finditer(src.code):
        op, name = m['op'], m['name']
        if not op:
            scope.clear()
        elif op in ('endClass', 'endNamespace'):
            if scope:
                scope.pop()
        elif name:
            while sections and sections[0][0] < m.start():
                section = sections.pop(0)[1]
            yield dict(src.at(m.start()), section=section, binding=op, name='.'.join(scope + [name]))
            if op.startswith(('begin', 'derive')):
                scope.append(name)


def scripts(path, code):
    hit = re.search(r'^\s*ardour\s*\{', code, re.M)
    if not hit:
        return {'file': path, 'line': 1, 'name': None, 'type': None}
    meta = code[hit.end():].split('}', 1)[0]
    t, n = TYPE.search(meta), NAME.search(meta)
    return {'file': path, 'line': code.count('\n', 0, hit.end()) + 1,
            'type': t[1] if t else None, 'name': n[2] if n else None,
            'example': Path(path).name.startswith('_'),
            'entrypoints': re.findall(r'^\s*function\s+([a-zA-Z_]\w*)\s*\(', code, re.M)}


def mcp_tools(schema_text, server_text):
    """Resolve the actual exported tools/list identifiers through canonical_tool_name()."""
    raw = re.search(r'R"mcp\((.*)\)mcp"', schema_text, re.S)
    aliases = re.search(r'aliases\[\]\s*=\s*\{(.*?)\};', server_text, re.S)
    groups = re.search(r'known_groups\[\]\s*=\s*\{(.*?)\};', server_text, re.S)
    if not (raw and groups and aliases):
        raise ValueError('Unknown MCP registration layout in this version of Ardour')
    names = re.findall(QUOTE, groups[1])
    lookup = {m[1]: (m[2], server_text.count('\n', 0, aliases.start(1)+m.start()) + 1)
              for m in re.finditer(r'\{\s*"([^"]+)",\s*"([^"]+)"\s*\}', aliases[1])}
    handlers = {}
    for line, text in enumerate(server_text.splitlines(), start=1):
        if re.match(r'\s*if\s*\(\s*tool_name\s*==', text):
            for name in re.findall(r'tool_name\s*==\s*"([^"]+)"', text):
                handlers[name] = line
    data = json.loads(raw[1])
    cursor = raw.start(1)
    for tool in data['tools']:
        name, schema = tool['name'], tool['inputSchema']
        marker = re.search(r'"name"\s*:\s*"' + re.escape(name) + '"', schema_text[cursor:])
        if not marker:
            raise ValueError(f'Cannot locate schema for tool {name}')
        cursor += marker.end()
        slash = name.replace('.', '/')
        if '/' not in slash:
            for group in names:
                if name.startswith(group + '_'):
                    slash = group + '/' + name[len(group)+1:]
                    break
        canonical, alias_line = lookup.get(slash, (slash, None))
        row = dict(file=MCP_SCHEMA, line=schema_text.count('\n', 0, cursor)+1,
                   name=name, normalized=slash, canonical=canonical,
                   parameters=list(schema.get('properties', {})),
                   required=schema.get('required', []),
                   schema_sha256=hashlib.sha256(json.dumps(schema, sort_keys=True).encode()).hexdigest())
        if alias_line:
            row['alias'] = dict(file=MCP_SERVER, line=alias_line)
        if canonical in handlers:
            row['dispatch'] = dict(file=MCP_SERVER, line=handlers[canonical])
        yield row


def git(root, *args):
    try:
        return subprocess.check_output(['git', '-C', str(root), *args],
                                       stderr=subprocess.DEVNULL, text=True).strip()
    except (OSError, subprocess.CalledProcessError):
        return None


def inventory(root):
    digest = hashlib.sha256()
    def read(rel):
        raw = (root / rel).read_bytes().replace(b'\r\n', b'\n')
        digest.update(rel.encode() + b'\0' + hashlib.sha256(raw).digest())
        return raw.decode('utf-8')
    def paths(pattern):
        return sorted(p.relative_to(root).as_posix() for p in root.glob(pattern))

    tables = {}
    schema, server = read(MCP_SCHEMA), read(MCP_SERVER)
    tables['mcp_tools'] = list(mcp_tools(schema, server))
    protocol = re.search(r'protocolVersion\\":\\"([\d-]+)', server)
    tables['actions'] = [row for f in paths('gtk2_ardour/*.cc') for row in actions(Source(f, read(f)))]
    tables['lua_bindings'] = [row for f in BINDINGS for row in bindings(Source(f, read(f)))]
    tables['lua_config'] = []
    for f, owner in CONFIG.items():
        src = Source(f, read(f))
        for m in re.finditer(r'^\s*((?:UI_)?CONFIG_VARIABLE(?:_SPECIAL)?)\s*\(', src.code, re.M):
            a = args(src.code, m.end())
            tables['lua_config'].append(dict(src.at(m.start(1)), owner=owner, variable=a[1],
                                             key=literal(a[2]), cpp_type=a[0]))
    for table, file in [('lua_signals', SIGNALS), ('editing_symbols', EDITING)]:
        src = Source(file, read(file))
        tables[table] = [dict(src.at(m.start(1)), kind=m[1], name=m[2]) for m in
                         re.finditer(r'^\s*([A-Z_]+)\s*\(\s*(\w+)', src.code, re.M)]
    tables['scripts'] = [scripts(f, read(f)) for f in paths('share/scripts/*.lua')]
    revision = git(root, 'rev-parse', 'HEAD') if (root / '.git').exists() else None
    dirty = git(root, 'status', '--porcelain', '--untracked-files=normal', '--',
                'gtk2_ardour', *BINDINGS, *CONFIG, MCP_SCHEMA, MCP_SERVER, 'share/scripts') if revision else None
    if not revision and digest.hexdigest() in KNOWN_INPUTS:
        revision, dirty = KNOWN_INPUTS[digest.hexdigest()], ''
    base = 'https://github.com/Ardour/ardour/blob/' + revision + '/' if revision and dirty == '' else None
    by_name = collections.defaultdict(list)
    for name in ('actions', 'lua_bindings'):
        for row in tables[name]:
            key = row.get('path', row.get('path_template')) if name == 'actions' else row['name']
            by_name[key].append(row)
    planned = []
    for command, sources in sorted(MAPPINGS.items()):
        matched = [dict(source=s, file=r['file'], line=r['line']) for s in sources for r in by_name[s]]
        if matched:
            planned.append(dict(command=command, proposed_tool=command,
                                status='proposal_only', evidence=matched,
                                unmatched=[s for s in sources if not by_name[s]]))
    acts = tables['actions']
    if base:
        for rows in [*tables.values(), *(item['evidence'] for item in planned)]:
            for row in rows:
                row['url'] = base + row['file'] + '#L' + str(row['line'])
        for row in tables['mcp_tools']:
            for key in ('alias', 'dispatch'):
                if key in row:
                    ref = row[key]
                    ref['url'] = base + ref['file'] + '#L' + str(ref['line'])
    methods = [r for r in tables['lua_bindings'] if r['binding'].endswith('Function')]
    counts = {k: len(v) for k, v in tables.items()}
    counts.update({
        'mcp_distinct_canonical_names': len({r['canonical'] for r in tables['mcp_tools']}),
        'mcp_tools_with_dispatch': sum('dispatch' in r for r in tables['mcp_tools']),
        'action_sites_with_slot': sum(r['has_slot_argument'] for r in acts),
        'action_sites_without_slot': sum(not r['has_slot_argument'] for r in acts),
        'action_dynamic_name_sites': sum(r['name'] is None for r in acts),
        'action_unresolved_group_sites': sum(r['group'] is None for r in acts),
        'action_path_templates': sum('path_template' in r for r in acts),
        'distinct_literal_paths_with_slot': len({r['path'] for r in acts if 'path' in r and r['has_slot_argument']}),
        'lua_named_function_sites': len(methods),
        'lua_distinct_function_names': len({r['name'] for r in methods}),
        'scripts_by_type': dict(sorted(collections.Counter((r['type'] or '?') for r in tables['scripts']).items())),
        'proposed_mappings': len(planned),
    })
    return {
        'schema': 1,
        'purpose': 'Static migration evidence only. No MCP endpoint or runtime availability is implied.',
        'source': {'revision': revision, 'input_sha256': digest.hexdigest(),
                   'mcp_http_protocol': protocol[1] if protocol else None,
                   'link_template': base + '{file}#L{line}' if base else None,
                   'line_base': 1, 'repository': 'https://github.com/Ardour/ardour'},
        'scope': [MCP_SCHEMA, MCP_SERVER, 'gtk2_ardour/*.cc action registrations',
                  *BINDINGS, *CONFIG, SIGNALS, EDITING, 'share/scripts/*.lua'],
        'limitations': ['Literal registration sites, not runtime counts. Unknown conditional branches are retained.',
                        'Dynamic names and action group expressions are not expanded. No resolution of inherited methods.',
                        'Named LuaBridge registrations only. Configuration getters/setters are represented by one variable row.',
                        'Script header heuristics only. No scripts executed. Mappings are hand-selected migration candidates.'],
        'counts': counts,
        'mcp_candidates': planned,
        **tables,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path, help='root of Ardour source tree')
    parser.add_argument('-o', '--output', type=Path, default=DEFAULT)
    parser.add_argument('--check', action='store_true', help='verify byte-for-byte without writing')
    opt = parser.parse_args()
    try:
        report = inventory(opt.source.resolve())
        data = (json.dumps(report, ensure_ascii=False, indent=2) + '\n').encode('utf-8')
        if opt.check:
            if opt.output.read_bytes() != data:
                parser.error('output differs from the current source inventory')
        else:
            opt.output.parent.mkdir(exist_ok=True, parents=True)
            opt.output.write_bytes(data)
        print(json.dumps(report['counts'], ensure_ascii=False))
    except (OSError, ValueError) as err:
        parser.error(str(err))


if __name__ == '__main__':
    main()
