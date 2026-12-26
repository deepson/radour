use super::Surface;
use mlua::{
    ChunkMode, Error, Function, HookTriggers, Lua, LuaOptions, LuaSerdeExt, Result as LuaResult,
    StdLib, Table, Value as LuaValue, VmState,
};
use serde_json::{Value, json};
use std::cell::Cell;
use std::time::{Duration, Instant};

/// Keep conversion bounded, including shared subtrees, cycles and sparse array keys.
/// Lua's memory budget cannot account for Rust allocations during conversion.
struct Budget {
    nodes: usize,
    bytes: usize,
}

impl Budget {
    // Allow a valid batch to reach schema validation. Scalar commands still
    // have the small budget, even if a script passes a huge shared subtree.
    // The catalog owns these shapes. Never take limits from the Lua input.
    fn arguments(fields: &Value) -> Self {
        const MAX: usize = 16384;
        fn cost(field: &Value) -> usize {
            if field["type"] != "array" {
                return 1;
            }
            let count = field["maxItems"].as_u64().unwrap_or(0).min(MAX as u64) as usize;
            (1 + count * cost(&field["items"])).min(MAX)
        }
        let fields = fields.as_object().expect("tool fields");
        let nodes = (1 + fields.values().map(cost).sum::<usize>()).clamp(16, MAX);
        Self {
            nodes,
            bytes: (nodes * 64).min(65536),
        }
    }
    fn text(&mut self, s: mlua::String) -> LuaResult<String> {
        self.bytes = self
            .bytes
            .checked_sub(s.as_bytes().len())
            .ok_or_else(|| Error::runtime("Too much text"))?;
        Ok(s.to_str()?.to_owned())
    }
    fn convert(&mut self, value: LuaValue, depth: usize) -> LuaResult<Value> {
        if depth > 24 || self.nodes == 0 {
            return Err(Error::runtime("Table too large or cyclic"));
        }
        self.nodes -= 1;
        match value {
            LuaValue::Nil => Ok(Value::Null),
            LuaValue::LightUserData(p) if p.0.is_null() => Ok(Value::Null),
            LuaValue::Boolean(v) => Ok(json!(v)),
            LuaValue::Integer(v) => Ok(json!(v)),
            LuaValue::Number(v) if v.is_finite() => Ok(json!(v)),
            LuaValue::String(s) => self.text(s).map(Value::String),
            LuaValue::Table(t) => {
                let mut object = serde_json::Map::new();
                let mut list = std::collections::BTreeMap::new();
                for entry in t.pairs::<LuaValue, LuaValue>() {
                    let (key, val) = entry?;
                    let entry = self.convert(val, depth + 1)?;
                    match key {
                        LuaValue::String(k) if list.is_empty() => {
                            object.insert(self.text(k)?, entry);
                        }
                        LuaValue::Integer(i) if i > 0 && object.is_empty() => {
                            list.insert(i, entry);
                        }
                        _ => return Err(Error::runtime("Use text keys or an array starting at 1")),
                    }
                }
                if list.is_empty() && (!object.is_empty() || !t.has_metatable()) {
                    Ok(Value::Object(object))
                } else if list
                    .last_key_value()
                    .is_some_and(|(k, _)| *k != list.len() as i64)
                {
                    Err(Error::runtime("Array contains holes"))
                } else {
                    Ok(Value::Array(list.into_values().collect()))
                }
            }
            _ => Err(Error::runtime("Expected JSON-compatible return value")),
        }
    }
}

fn run(
    surface: Surface,
    source: &str,
    mut invoke: impl FnMut(&str, Value) -> Result<Value, String> + 'static,
) -> LuaResult<Value> {
    let lua = Lua::new_with(
        StdLib::MATH | StdLib::TABLE | StdLib::STRING | StdLib::UTF8,
        LuaOptions::default(),
    )?;
    lua.set_memory_limit(16 * 1024 * 1024)?;
    let env = lua.create_table()?;
    let globals = lua.globals();
    for key in [
        "assert", "error", "ipairs", "next", "pairs", "select", "tonumber", "tostring", "type",
        "math", "table", "string", "utf8", "_VERSION",
    ] {
        env.set(key, globals.get::<LuaValue>(key)?)?;
    }
    // String methods also use this table through the built-in string metatable.
    let strings = env.get::<Table>("string")?;
    for key in ["dump", "gsub", "match", "gmatch", "find"] {
        strings.set(key, LuaValue::Nil)?;
    }
    let started = Instant::now();
    let remaining = Cell::new(2000u32);
    let expired = move || started.elapsed() > Duration::from_secs(10);
    lua.set_hook(
        HookTriggers::new().every_nth_instruction(1000),
        move |_, _| {
            if remaining.get() == 0 || expired() {
                return Err(Error::runtime("Lua instruction or time limit reached"));
            }
            remaining.set(remaining.get() - 1);
            Ok(VmState::Continue)
        },
    )?;
    let commands = surface.catalog();
    let mut calls = 0u32;
    let dispatch = lua.create_function_mut(move |lua, (name, input): (String, LuaValue)| {
        calls += 1;
        if calls > 256 || expired() {
            return Err(Error::runtime("Lua call or time limit reached"));
        }
        let tool = commands
            .iter()
            .find(|t| t.name == name)
            .ok_or_else(|| Error::runtime("Unknown command"))?;
        let mut args = if input.is_nil() {
            json!({})
        } else {
            Budget::arguments(&tool.fields).convert(input, 0)?
        };
        // Lua has only one kind of empty table. Resolve it from the tool's
        // declared field type, then apply the same validation as for JSON.
        if let Some(fields) = args.as_object_mut() {
            for (key, item) in fields {
                if tool.fields[key.as_str()]["type"] == "array"
                    && item.as_object().is_some_and(|map| map.is_empty())
                {
                    *item = Value::Array(Vec::new());
                }
            }
        }
        tool.validate(&args).map_err(Error::runtime)?;
        let reply = invoke(tool.name, args).map_err(Error::runtime)?;
        lua.to_value(&reply)
    })?;
    let daw = lua.create_table()?;
    daw.set("call", dispatch.clone())?;
    let bind: Function = lua
        .load("return function(call,key) return function(args) return call(key,args) end end")
        .eval()?;
    for tool in surface.catalog() {
        let (group, method) = tool.name.split_once('.').unwrap();
        if !daw.contains_key(group)? {
            daw.set(group, lua.create_table()?)?;
        }
        let namespace = daw.get::<Table>(group)?;
        namespace.set(
            method,
            bind.call::<Function>((dispatch.clone(), tool.name))?,
        )?;
    }
    env.set("daw", daw)?;
    let result = lua
        .load(source)
        .set_name("user.lua")
        .set_mode(ChunkMode::Text)
        .set_environment(env)
        .call::<LuaValue>(())?;
    Budget {
        nodes: 65536,
        bytes: 1024 * 1024,
    }
    .convert(result, 0)
}

/// Run trusted, explicitly selected UTF-8 Lua source with the same validated actions as MCP.
/// Runs off the audio and UI threads. This is a reduced environment, not OS isolation.
pub fn run_lua(
    source: &str,
    invoke: impl FnMut(&str, Value) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    run_lua_with(Surface::Project, source, invoke)
}
pub fn run_lua_with(
    surface: Surface,
    source: &str,
    invoke: impl FnMut(&str, Value) -> Result<Value, String> + 'static,
) -> Result<Value, String> {
    if source.len() > 256 * 1024 {
        return Err("Lua script exceeds 256 KiB".into());
    }
    run(surface, source, invoke).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_lua_paths_share_catalog() {
        let value = run_lua(
            r#"
            assert(io==nil and os==nil and require==nil and load==nil and debug==nil)
            local state=daw.session.status()
            return {status=state, change=daw.call("midi.tempo",{bpm=110})}
        "#,
            |name, args| Ok(json!({"name":name,"args":args})),
        )
        .unwrap();
        assert_eq!(value["status"]["name"], "session.status");
        assert_eq!(value["change"]["args"]["bpm"], 110);
    }
    #[test]
    fn empty_table_uses_array_field_schema_without_relaxing_validation() {
        let run = |routes: &str| {
            run_lua_with(
                Surface::Live,
                &format!(
                    "return daw.workspace.rta{{visible=true,pause=false,routes={routes},speed='slow',warp='medium'}}"
                ),
                |_, args| Ok(args),
            )
        };
        assert_eq!(run("{}").unwrap()["routes"], json!([]));
        assert_eq!(run("{'a','b'}").unwrap()["routes"], json!(["a", "b"]));
        for bad in ["{x=2}", "{[2]='x'}", "{'a','a'}", "{{}}"] {
            assert!(run(bad).is_err());
        }
        assert_eq!(
            run_lua_with(
                Surface::Live,
                "return daw.session.status({})",
                |_, args| Ok(args)
            )
            .unwrap(),
            json!({})
        );
    }
    #[test]
    fn exact_note_batch_limit_is_reachable_from_lua() {
        let run = |n: usize| {
            run_lua_with(
                Surface::Live,
                &format!(
                    r#"
            local src, dst={{}},{{}}
            for i=1,{n} do
                src[i]={{i*120,60,48,100,0,64}}
                dst[i]={{i*120,64,48,100,0,64}}
            end
            return daw.music.notes{{clip="820",mode="change",before=src,after=dst}}
        "#
                ),
                |name, args| {
                    assert_eq!(name, "music.notes");
                    Ok(json!(args["after"].as_array().unwrap().len()))
                },
            )
        };
        assert_eq!(run(1024).unwrap(), json!(1024));
        assert!(run(1025).is_err());
    }
    #[test]
    fn rejects_invalid_and_unbounded_input() {
        for s in [
            "return daw.call('shell.exec')",
            "return daw.midi.tempo{bpm=-1}",
            "return daw.fx.rename{slot=0,label='  '}",
            "local t={} t.t=t return t",
            "while true do end",
            "return loadfile('no')",
        ] {
            assert!(run_lua(s, |_, _| unreachable!()).is_err());
        }
    }
}
