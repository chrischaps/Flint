//! `extends`: an emitter that starts from another emitter of its effect
//! and writes only what it changes (#1729).
//!
//! ```toml
//! [[emitters]]
//! name = "linear"
//! color = { keys = [ .. ], interp = "linear" }
//! shape_offset = [-1.3, 0.0, 0.0]
//!
//! [[emitters]]
//! name = "step"
//! extends = "linear"
//! color = { interp = "step" }      # the keys are linear's
//! shape_offset = [1.3, 0.0, 0.0]
//! ```
//!
//! The rule is one merge, done on the TOML before anything reads it, so an
//! extending emitter is an ordinary emitter from then on. An emitter's table
//! starts as its base's (the base's own `extends` already applied, its
//! `name` and `extends` left out), and each key the emitter writes goes over
//! it:
//!
//! - a **table** merges key by key, recursively (`color = { interp = .. }`,
//!   `shape = { radius = .. }`, `on_death = { count = .. }`), unless it
//!   changes the table's form: a different `kind` (a cone over a sphere) or
//!   a curve of another form (`keys` over `start`/`end`). Then it replaces;
//! - anything else replaces: numbers, strings, and every **array**
//!   (`forces`, `bursts`, a curve's `keys`), which are never merged.
//!
//! An emitter can't take away a key its base writes; it can only write
//! another value. [`diff_value`] is the inverse of [`merge_value`]: what an
//! emitter must write over its base to be what it is, which is what the
//! effect editor saves.

use toml::{Table, Value};

/// The key, beside `name`, that is an emitter's own and never inherited.
pub const KEY: &str = "extends";

/// The form a table is in, where it says: its `kind`, or a curve's `keys`
/// or `start`/`end`. `None` for a table that says nothing of its form
/// (`{ interp = "step" }`, `{ radius = 0.2 }`), which merges into any.
fn form(t: &Table) -> Option<String> {
    if let Some(kind) = t.get("kind") {
        return Some(format!("kind {kind}"));
    }
    if t.contains_key("keys") {
        return Some("keys".into());
    }
    if t.contains_key("start") || t.contains_key("end") {
        return Some("start/end".into());
    }
    None
}

fn same_form(a: &Table, b: &Table) -> bool {
    match (form(a), form(b)) {
        (Some(x), Some(y)) => x == y,
        _ => true,
    }
}

/// `over` written over `base`: tables of one form merge key by key,
/// everything else replaces.
pub fn merge_value(base: &Value, over: &Value) -> Value {
    match (base, over) {
        (Value::Table(b), Value::Table(o)) if same_form(b, o) => {
            let mut merged = b.clone();
            for (k, v) in o {
                let value = match merged.get(k) {
                    Some(bv) => merge_value(bv, v),
                    None => v.clone(),
                };
                merged.insert(k.clone(), value);
            }
            Value::Table(merged)
        }
        _ => over.clone(),
    }
}

/// What must be written over `base` to make `child`: `None` when they are
/// already equal, the differing keys of a table of the same form, else
/// `child` whole. `merge_value(base, &diff_value(base, child)?) == child`
/// whenever `child` keeps every key of a table `base` has (a merge can't
/// take a key away, so a table that drops one is written whole).
pub fn diff_value(base: &Value, child: &Value) -> Option<Value> {
    if base == child {
        return None;
    }
    if let (Value::Table(b), Value::Table(c)) = (base, child) {
        if same_form(b, c) && b.keys().all(|k| c.contains_key(k)) {
            let mut diff = Table::new();
            for (k, cv) in c {
                let d = match b.get(k) {
                    Some(bv) => diff_value(bv, cv),
                    None => Some(cv.clone()),
                };
                if let Some(d) = d {
                    diff.insert(k.clone(), d);
                }
            }
            // A diff that no longer names the form would merge into a base
            // of another form; say it, as the child does
            if form(&diff).is_none() {
                if let Some(kind) = c.get("kind") {
                    diff.insert("kind".into(), kind.clone());
                }
            }
            return Some(Value::Table(diff));
        }
    }
    Some(child.clone())
}

/// Where `base` moved from `old` to `new`, `child` moves with it wherever
/// it still is what `old` was: the effect editor's edit of a base reaching
/// the emitters that extend it. A key `child` changed stays its own.
pub fn follow_value(child: &Value, old: &Value, new: &Value) -> Value {
    if child == old {
        return new.clone();
    }
    if let (Value::Table(c), Value::Table(o), Value::Table(n)) = (child, old, new) {
        if same_form(c, o) && same_form(o, n) {
            return Value::Table(follow_table(c, o, n, &[]));
        }
    }
    child.clone()
}

/// [`follow_value`] key by key over a table, leaving `skip`'s keys alone.
pub fn follow_table(child: &Table, old: &Table, new: &Table, skip: &[&str]) -> Table {
    let mut out = child.clone();
    let keys: std::collections::BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    for k in keys {
        if skip.contains(&k.as_str()) {
            continue;
        }
        match (child.get(k), old.get(k), new.get(k)) {
            (Some(c), Some(o), Some(n)) => {
                out.insert(k.clone(), follow_value(c, o, n));
            }
            // The base took a key away the child had from it
            (Some(c), Some(o), None) if c == o => {
                out.remove(k);
            }
            // The base gained a key the child doesn't write
            (None, None, Some(n)) => {
                out.insert(k.clone(), n.clone());
            }
            _ => {}
        }
    }
    out
}

/// An emitter's table merged over its (already resolved) base's.
pub fn merge_emitter(base: &Table, own: &Table) -> Table {
    let mut merged = base.clone();
    merged.remove("name");
    merged.remove(KEY);
    for (k, v) in own {
        let value = match merged.get(k) {
            Some(bv) => merge_value(bv, v),
            None => v.clone(),
        };
        merged.insert(k.clone(), value);
    }
    merged
}

/// `emitter "name"`, or `emitters[i]` for one with no name.
pub fn label(t: &Table, i: usize) -> String {
    match t.get("name").and_then(Value::as_str) {
        Some(name) if !name.is_empty() => format!("emitter \"{name}\""),
        _ => format!("emitters[{i}]"),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Unseen,
    Visiting,
    Done,
    Failed,
}

struct Resolver<'a> {
    tables: &'a [Table],
    names: Vec<Option<&'a str>>,
    state: Vec<State>,
    out: Vec<Option<Table>>,
    path: Vec<usize>,
}

impl Resolver<'_> {
    fn index(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| *n == Some(name))
    }

    fn name(&self, i: usize) -> &str {
        self.names[i].unwrap_or("")
    }

    /// `Err(None)`: failed, already said at another emitter.
    fn visit(&mut self, i: usize) -> Result<(), Option<String>> {
        match self.state[i] {
            State::Done => return Ok(()),
            State::Failed => return Err(None),
            State::Unseen | State::Visiting => {}
        }
        let tables = self.tables;
        let own = &tables[i];
        let Some(ext) = own.get(KEY) else {
            self.out[i] = Some(own.clone());
            self.state[i] = State::Done;
            return Ok(());
        };
        let me = label(own, i);
        let fail = |r: &mut Self, said: String| {
            r.state[i] = State::Failed;
            Err(Some(said))
        };
        let Some(base) = ext.as_str() else {
            return fail(
                self,
                format!("{me} extends: must be the name of another emitter in this effect"),
            );
        };
        let Some(b) = self.index(base) else {
            let hint = flint_core::diagnostic::did_you_mean(
                base,
                self.names
                    .iter()
                    .flatten()
                    .copied()
                    .filter(|n| !n.is_empty()),
            )
            .map(|h| format!(" ({h})"))
            .unwrap_or_default();
            return fail(
                self,
                format!("{me} extends \"{base}\", which is not an emitter in this effect{hint}"),
            );
        };
        if b == i {
            return fail(self, format!("{me} extends itself"));
        }
        self.state[i] = State::Visiting;
        self.path.push(i);
        if let Some(at) = self.path.iter().position(|&p| p == b) {
            // path[k] extends path[k + 1], and i extends b: b..=i is the
            // cycle, said from where it was entered
            let cycle: Vec<usize> = self.path[at..].to_vec();
            let mut said = format!(
                "emitter \"{}\" extends \"{}\"",
                self.name(cycle[0]),
                self.name(cycle[1])
            );
            for &c in &cycle[2..] {
                said.push_str(&format!(", which extends \"{}\"", self.name(c)));
            }
            said.push_str(&format!(
                ", which extends \"{}\": a cycle",
                self.name(cycle[0])
            ));
            for c in cycle {
                self.state[c] = State::Failed;
            }
            self.path.pop();
            return Err(Some(said));
        }
        let res = self.visit(b);
        self.path.pop();
        if let Err(e) = res {
            self.state[i] = State::Failed;
            return Err(e);
        }
        let base_table = self.out[b].as_ref().expect("a visited base is resolved");
        self.out[i] = Some(merge_emitter(base_table, own));
        self.state[i] = State::Done;
        Ok(())
    }
}

/// Every emitter table with its `extends` applied: the base's table, with
/// the emitter's own keys over it. A base may itself extend, and may come
/// later in the file. Errors name the emitter and its base, one line each:
/// `emitter "step" extends "liner", which is not an emitter in this effect
/// (did you mean `linear`?)`, or `emitter "a" extends "b", which extends
/// "a": a cycle`.
pub fn resolve_tables(tables: &[Table]) -> Result<Vec<Table>, Vec<String>> {
    if !tables.iter().any(|t| t.contains_key(KEY)) {
        return Ok(tables.to_vec());
    }
    let mut r = Resolver {
        tables,
        names: tables
            .iter()
            .map(|t| t.get("name").and_then(Value::as_str))
            .collect(),
        state: vec![State::Unseen; tables.len()],
        out: vec![None; tables.len()],
        path: Vec::new(),
    };
    let mut said = Vec::new();
    for i in 0..tables.len() {
        if let Err(Some(e)) = r.visit(i) {
            said.push(e);
        }
    }
    if !said.is_empty() {
        return Err(said);
    }
    Ok(r.out.into_iter().map(|t| t.expect("resolved")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Value {
        toml::from_str::<Table>(&format!("x = {s}")).unwrap()["x"].clone()
    }

    fn tables(text: &str) -> Vec<Table> {
        let t: Table = toml::from_str(text).unwrap();
        t["emitters"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e.as_table().unwrap().clone())
            .collect()
    }

    #[test]
    fn a_table_merges_and_an_array_replaces() {
        let base = v("{ keys = [1, 2], interp = \"linear\" }");
        assert_eq!(
            merge_value(&base, &v("{ interp = \"step\" }")),
            v("{ keys = [1, 2], interp = \"step\" }")
        );
        assert_eq!(merge_value(&v("[1, 2, 3]"), &v("[4]")), v("[4]"));
        // Another form replaces: a ramp over keys, a cone over a sphere
        assert_eq!(
            merge_value(&base, &v("{ start = 1, end = 2 }")),
            v("{ start = 1, end = 2 }")
        );
        assert_eq!(
            merge_value(
                &v("{ kind = \"sphere\", radius = 1 }"),
                &v("{ kind = \"cone\", angle = 5 }")
            ),
            v("{ kind = \"cone\", angle = 5 }")
        );
        assert_eq!(
            merge_value(
                &v("{ kind = \"sphere\", radius = 1 }"),
                &v("{ radius = 2 }")
            ),
            v("{ kind = \"sphere\", radius = 2 }")
        );
    }

    #[test]
    fn diff_is_what_merges_back() {
        let cases = [
            (
                "{ keys = [1, 2], interp = \"linear\" }",
                "{ keys = [1, 2], interp = \"step\" }",
            ),
            (
                "{ kind = \"sphere\", radius = 1 }",
                "{ kind = \"cone\", angle = 5 }",
            ),
            (
                "{ kind = \"sphere\", radius = 1 }",
                "{ kind = \"sphere\", radius = 3 }",
            ),
            ("[1, 2]", "[1, 2, 3]"),
            ("{ start = 1, end = 2 }", "{ keys = [1] }"),
            ("{ a = { b = 1, c = 2 } }", "{ a = { b = 1, c = 3 } }"),
            ("4", "{ start = 1, end = 2 }"),
        ];
        for (base, child) in cases {
            let (base, child) = (v(base), v(child));
            let diff = diff_value(&base, &child).unwrap();
            assert_eq!(
                merge_value(&base, &diff),
                child,
                "{base} -> {child}: {diff}"
            );
        }
        assert_eq!(
            diff_value(
                &v("{ keys = [1], interp = \"linear\" }"),
                &v("{ keys = [1], interp = \"step\" }")
            ),
            Some(v("{ interp = \"step\" }"))
        );
        assert_eq!(diff_value(&v("1"), &v("1")), None);
    }

    #[test]
    fn a_child_follows_its_base_where_it_was_the_base() {
        let old = v("{ rate = 1, color = { keys = [1], interp = \"linear\" }, size = 2 }");
        let new = v("{ rate = 5, color = { keys = [1], interp = \"step\" }, size = 3 }");
        let child = v("{ rate = 1, color = { keys = [9], interp = \"linear\" }, size = 7 }");
        assert_eq!(
            follow_value(&child, &old, &new),
            v("{ rate = 5, color = { keys = [9], interp = \"step\" }, size = 7 }")
        );
    }

    #[test]
    fn bases_resolve_in_any_order_and_chain() {
        let t = tables(
            r#"
            [[emitters]]
            name = "c"
            extends = "b"
            size = 3

            [[emitters]]
            name = "a"
            rate = 1
            size = 1
            color = { keys = [1, 2], interp = "linear" }

            [[emitters]]
            name = "b"
            extends = "a"
            rate = 2
            color = { interp = "step" }
            "#,
        );
        let out = resolve_tables(&t).unwrap();
        assert_eq!(out[0]["name"], v("\"c\""));
        assert_eq!(out[0]["extends"], v("\"b\""));
        assert_eq!(out[0]["rate"], v("2"));
        assert_eq!(out[0]["size"], v("3"));
        assert_eq!(out[0]["color"], v("{ keys = [1, 2], interp = \"step\" }"));
        assert_eq!(out[1], t[1]);
    }

    #[test]
    fn a_missing_base_or_a_cycle_names_both_emitters() {
        let missing = tables(
            r#"
            [[emitters]]
            name = "linear"
            [[emitters]]
            name = "smooth"
            extends = "linaer"
            [[emitters]]
            name = "late"
            extends = "smooth"
            "#,
        );
        assert_eq!(
            resolve_tables(&missing).unwrap_err(),
            ["emitter \"smooth\" extends \"linaer\", which is not an emitter in this effect (did you mean `linear`?)"]
        );
        let cycle = tables(
            r#"
            [[emitters]]
            name = "a"
            extends = "b"
            [[emitters]]
            name = "b"
            extends = "c"
            [[emitters]]
            name = "c"
            extends = "a"
            [[emitters]]
            name = "d"
            extends = "c"
            [[emitters]]
            name = "e"
            extends = "e"
            "#,
        );
        assert_eq!(
            resolve_tables(&cycle).unwrap_err(),
            [
                "emitter \"a\" extends \"b\", which extends \"c\", which extends \"a\": a cycle",
                "emitter \"e\" extends itself",
            ]
        );
        let two = tables(
            r#"
            [[emitters]]
            name = "a"
            extends = "b"
            [[emitters]]
            name = "b"
            extends = "a"
            "#,
        );
        assert_eq!(
            resolve_tables(&two).unwrap_err(),
            ["emitter \"a\" extends \"b\", which extends \"a\": a cycle"]
        );
    }
}
