// SPDX-License-Identifier: GPL-3.0-or-later
// Use the very bytes embedded in the final HTML, not another native build.
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';

const html = readFileSync(process.argv[2], 'utf8');
const bytes = Buffer.from(html.match(/const wasm64 = "([A-Za-z0-9+/=]+)"/)[1], 'base64');
const { instance, module } = await WebAssembly.instantiate(bytes, {});
assert.deepEqual(WebAssembly.Module.imports(module), []);
const w = instance.exports;
const read = (p, n) => Buffer.from(w.memory.buffer, p, n).toString('utf8');
const message = () => read(w.message(), w.message_len());
const send = b => {const ptr=w.prepare(b.length); new Uint8Array(w.memory.buffer, ptr, b.length).set(b)};

send(Buffer.from('\ufeff1\r\n00:00:01,010 --> 00:00:02,100\r\nОля: Привет!', 'utf16le'));
assert.equal(w.load_cues(), 1);
const [start, end, actor, length] = new Float64Array(w.memory.buffer, w.rows(), 6);
assert.deepEqual([start, end, read(actor, length)], [1010, 2100, 'Оля']);
send(Buffer.from('[Events]\nFormat: Actor,Start,End,Text\nDialogue: Пётр,0:00:02.03,0:00:03.40,Конец\nDialogue: Лена,0:00:01.07,0:00:03.00,Начало'));
assert.equal(w.load_cues(), 2);
send(Buffer.from('(?i)^пётр$'));
assert.equal(w.filter_cues(), 1);
assert.equal(new Uint32Array(w.memory.buffer, w.matches(), 1)[0], 1);
send(Buffer.from('('));
assert.equal(w.filter_cues(), -1);
assert.match(message(), /Ошибка/);
send(Buffer.from('bad file'));
assert.equal(w.load_cues(), -1);
send(Buffer.alloc(0));
assert.equal(w.filter_cues(), 2);
assert.equal(w.prepare(32 * 1024 * 1024 + 1), 0);
for (const conflict of [false, true]) {
    w.merge_edits(conflict, 4, -3);
    assert.match(message(), conflict ? /Дубль 1.*-3 дБ/ : /Финал.*-3 дБ/);
}
assert.equal(w.follow_position(500, 300, false), 300);
assert.equal(w.follow_position(500, 300, true), 500);
assert.equal(w.follow_position(750, 500, true), 750);
assert.equal(w.follow_position(925, 750, false), 750);
console.log('PASS  WebAssembly offline • SRT/ASS • regex • merge • follow');
