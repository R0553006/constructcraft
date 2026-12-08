use super::*;
use serde_json::json;

const TIME: Duration = Duration::from_secs(30);

fn exec(source: &str) -> Finished {
    exec_with(source, &mut |op, _| match op {
        "module" => Ok(Value::Null),
        _ => Err(Failure::new(format!("no host function {op}"))),
    })
}

fn exec_with(source: &str, host: &mut Host<'_>) -> Finished {
    let mut python = Python::new(3).unwrap();
    python.run(Job::Exec { source: source.into(), filename: "t.py".into(), args: json!({"n": 3}) }, TIME, host)
}

fn message(f: &Finished) -> String {
    f.result.as_ref().unwrap_err().message.clone()
}

#[test]
fn a_script_returns_its_result_and_prints() {
    let out = exec(
        "import math\nprint('a', 1, None)\nprint('x\\ny')\nresult = {'r': math.sqrt(16), 'n': ccad.args['n'], 'l': (1, [True])}",
    );
    assert_eq!(out.result, Ok(json!({"r": 4.0, "n": 3, "l": [1, [true]]})));
    assert_eq!(out.output, vec!["a 1 None", "x", "y"]);
    assert_eq!(exec("x = 1").result, Ok(Value::Null));
}

#[test]
fn errors_say_where() {
    let out = exec("x = 1\nraise ValueError('nope')");
    assert_eq!(message(&out), "t.py:2: ValueError: nope");
    let out = exec("def f(:\n  pass");
    assert!(message(&out).contains("SyntaxError"), "{}", message(&out));
}

#[test]
fn nothing_reaches_the_computer() {
    for (source, expected) in [
        ("open('x.txt')", "NameError"),
        ("import os", "no module named"),
        ("import sys", "no module named"),
        ("import _io", "no module named"),
        ("import nt", "no module named"),
        ("import posix", "no module named"),
        ("import socket", "no module named"),
        ("import _ccad", "no module named"),
        ("from . import x", "relative imports"),
        ("input()", "NameError"),
    ] {
        let out = exec(source);
        assert!(message(&out).contains(expected), "{source}: {}", message(&out));
    }
    // What import machinery the interpreter keeps cannot open files either.
    let out = exec(
        "io = [c for c in object.__subclasses__() if c.__name__ == 'BuiltinImporter'][0].load_module('_io')\n\
         io.FileIO('Cargo.toml')",
    );
    assert!(out.result.is_err(), "{:?}", out.result);
}

#[test]
fn deep_recursion_is_an_error() {
    let out = exec("def f(n): return f(n + 1)\nf(0)");
    assert!(message(&out).contains("RecursionError"), "{}", message(&out));
    // The limit cannot be raised.
    let out = exec(
        "sys = [c for c in object.__subclasses__() if c.__name__ == 'BuiltinImporter'][0].load_module('sys')\n\
         sys.setrecursionlimit(10**6)",
    );
    assert!(message(&out).contains("setrecursionlimit"), "{}", message(&out));
}

#[test]
fn time_runs_out() {
    let mut host = |_: &str, _: Value| Ok(Value::Null);
    // A loop that stops at the first interrupt leaves the interpreter usable.
    let mut python = Python::new(3).unwrap();
    let out = python.run(
        Job::Exec { source: "while True: pass".into(), filename: "t.py".into(), args: Value::Null },
        Duration::from_millis(200),
        &mut host,
    );
    assert_eq!(message(&out), TIME_SPENT);
    let out = python.run(
        Job::Exec { source: "result = 2".into(), filename: "t.py".into(), args: Value::Null },
        TIME,
        &mut host,
    );
    assert_eq!(out.result, Ok(json!(2)));
    // Catching the interrupt does not help: it comes again. This run never stops, so it comes
    // last: its thread keeps spinning after it is given up, and takes processor time and
    // wake-ups from any interpreter interrupted after it (the usable one above was once given
    // up too, on a busy machine).
    let mut python = Python::new(3).unwrap();
    let start = Instant::now();
    let source = "while True:
  try:
    while True: pass
  except BaseException:
    pass";
    let out = python.run(
        Job::Exec { source: source.into(), filename: "t.py".into(), args: Value::Null },
        Duration::from_millis(200),
        &mut host,
    );
    assert_eq!(message(&out), TIME_SPENT);
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
}

#[test]
fn host_calls_and_command_errors() {
    let mut calls = Vec::new();
    let mut host = |op: &str, v: Value| {
        calls.push((op.to_string(), v.clone()));
        match v.get("name").and_then(Value::as_str) {
            Some("bad") => Err(Failure::with_code("not_found", "no such thing")),
            _ => Ok(json!({"ok": true})),
        }
    };
    let source = "r = ccad.run('good', {'a': 1}, b=2)\n\
                  _, err = ccad.try_run('bad')\n\
                  try:\n  ccad.run('bad')\nexcept ccad.CommandError as e:\n  caught = (e.code, e.message)\n\
                  result = [r, err, caught]";
    let out = exec_with(source, &mut host);
    assert_eq!(
        out.result,
        Ok(json!([{"ok": true}, {"code": "not_found", "message": "no such thing"}, ["not_found", "no such thing"]]))
    );
    // Uncaught, the command's error keeps its code.
    let out = exec_with("ccad.run('bad')", &mut host);
    assert_eq!(out.result, Err(Failure::with_code("not_found", "no such thing")));
    assert_eq!(calls[0], ("run".to_string(), json!({"name": "good", "args": {"a": 1, "b": 2}})));
}

#[test]
fn values_that_cannot_be_passed() {
    for (source, expected) in [
        ("result = {1: 2}", "dict key"),
        ("result = 2**70", "64 bits"),
        ("result = float('nan')", "not finite"),
        ("result = object()", "cannot be passed"),
        ("result = []\nresult.append(result)", "too deep"),
    ] {
        let out = exec(source);
        assert!(message(&out).contains(expected), "{source}: {}", message(&out));
    }
    assert_eq!(
        exec("result = ccad.json.decode(ccad.json.encode({'a': [1, 2.5, None]}))").result,
        Ok(json!({"a": [1, 2.5, null]}))
    );
}

#[test]
fn registered_functions_and_modules() {
    let mut python = Python::new(3).unwrap();
    let mut registered = Vec::new();
    let mut host = |op: &str, v: Value| match op {
        "command" => {
            registered.push(v);
            Ok(Value::Null)
        }
        "module" if v == json!("helpers") => {
            Ok(json!({"source": "def double(x):\n    return 2 * x\n", "filename": "p/helpers.py"}))
        }
        "module" => Ok(Value::Null),
        _ => Err(Failure::new("unexpected")),
    };
    let source = "import helpers\n\
                  @ccad.command(kind='query')\n\
                  def twice(args):\n    \"\"\"Twice n.\"\"\"\n    return helpers.double(args['n'])\n\
                  ccad.command('other', run=lambda args: 1)";
    let out = python.run(
        Job::Exec { source: source.into(), filename: "p/main.py".into(), args: Value::Null },
        TIME,
        &mut host,
    );
    assert_eq!(out.result, Ok(Value::Null), "{:?}", out.result);
    assert_eq!(registered[0], json!({"name": "twice", "description": "Twice n.", "kind": "query", "handle": 0}));
    assert_eq!(registered[1]["name"], json!("other"));
    let handle = registered[0]["handle"].as_u64().unwrap();
    let out = python.run(Job::Call { handle, arg: json!({"n": 21}) }, TIME, &mut |_, _| Ok(Value::Null));
    assert_eq!(out.result, Ok(json!(42)));
    let out = python.run(
        Job::Exec { source: "import nothere".into(), filename: "p/main.py".into(), args: Value::Null },
        TIME,
        &mut |_, _| Ok(Value::Null),
    );
    assert!(message(&out).contains("no module named"), "{}", message(&out));
}

/// Sizes past the address space fail before any allocation. A size that
/// only exceeds the machine's memory is not used: where the system
/// overcommits (macOS) the allocation succeeds and the run ends at its time
/// limit instead.
#[test]
fn memory_errors_are_errors() {
    assert!(message(&exec("x = [1] * (2**62)")).contains("MemoryError"));
    assert!(message(&exec("x = 'x' * (2**62)")).contains("MemoryError"));
}

/// RustPython runs bytecode without checking it: code objects come only
/// from compiling source.
#[test]
fn code_objects_cannot_be_forged() {
    let importer = "[c for c in object.__subclasses__() if c.__name__ == 'BuiltinImporter'][0]";
    for (source, expected) in [
        ("(lambda: 0).__code__", "__code__"),
        ("compile('1', 's', 'eval').replace(co_code=bytes([255]) * 64)", "replace"),
        (
            "c = compile('1', 's', 'eval')
type(c)(*([0] * 16))",
            "cannot be made",
        ),
        (&format!("{importer}.load_module('marshal').loads(b'')"), "loads"),
    ] {
        let out = exec(source);
        assert!(message(&out).contains(expected), "{source}: {}", message(&out));
    }
    // Compiling source still works.
    assert_eq!(exec("result = eval(compile('6 * 7', 's', 'eval'))").result, Ok(json!(42)));
}
