//! The walk of a script's syntax tree: what a file calls, imports and names
//! (split out of check.rs, #2226).

use super::*;

// ------------------------------------------------------------- the walk ---

/// The kind of a literal argument, for the checks that read literals.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Lit {
    Int,
    Float(f64),
    Bool,
    Str,
    Array,
    Map,
}

impl Lit {
    pub(super) fn of(e: &Expr) -> Option<Lit> {
        Some(match e {
            Expr::IntegerConstant(..) => Lit::Int,
            Expr::FloatConstant(f, _) => Lit::Float(**f),
            Expr::BoolConstant(..) => Lit::Bool,
            Expr::StringConstant(..) | Expr::InterpolatedString(..) => Lit::Str,
            Expr::Array(..) => Lit::Array,
            Expr::Map(..) => Lit::Map,
            Expr::DynamicConstant(d, _) => {
                if d.is_int() {
                    Lit::Int
                } else if d.is_float() {
                    Lit::Float(d.as_float().unwrap_or(0.5))
                } else if d.is_array() {
                    Lit::Array
                } else if d.is_map() {
                    Lit::Map
                } else if d.is_string() {
                    Lit::Str
                } else if d.is_bool() {
                    Lit::Bool
                } else {
                    return None;
                }
            }
            // `-1` and `-0.5`, if the parser left the minus as a call
            Expr::FnCall(x, _) if x.name == "-" && x.args.len() == 1 => {
                match Lit::of(&x.args[0])? {
                    Lit::Int => Lit::Int,
                    Lit::Float(f) => Lit::Float(-f),
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    pub(super) fn described(self) -> String {
        match self {
            Lit::Int => "an int".to_string(),
            Lit::Float(f) => format!("the float {f}"),
            Lit::Bool => "a bool".to_string(),
            Lit::Str => "a string".to_string(),
            Lit::Array => "an array".to_string(),
            Lit::Map => "a map".to_string(),
        }
    }
}

/// Whether a parameter of `kind` (as the registry names it) takes `lit`.
/// A kind this doesn't know takes anything.
pub(super) fn accepts(kind: &str, lit: Lit) -> bool {
    match kind {
        "num" => matches!(lit, Lit::Int | Lit::Float(_)),
        // `num` on the typed path: exactly a float
        "float" => matches!(lit, Lit::Float(_)),
        "int" => match lit {
            Lit::Int => true,
            Lit::Float(f) => f.fract() == 0.0,
            _ => false,
        },
        "bool" => lit == Lit::Bool,
        "entity" | "entity?" | "entity or ()" => lit == Lit::Int,
        "str" => lit == Lit::Str,
        "map" => lit == Lit::Map,
        "array" | "color array" => lit == Lit::Array,
        "color" => matches!(lit, Lit::Array | Lit::Str),
        _ => true,
    }
}

/// What a kind wants, for the hint.
pub(super) fn wants(kind: &str) -> &'static str {
    match kind {
        "num" => "a num is an int or a float",
        "float" => "the function is typed: a float, written with a point (`1.0`)",
        "int" => "an int, or a float with nothing after the point",
        "bool" => "true or false",
        "entity" | "entity?" => "an entity id, an int",
        "entity or ()" => "an entity id, an int, or () for none",
        "str" => "a string",
        "map" => "a map, #{ ... }",
        "array" | "color array" => "an array, [ ... ]",
        "color" => "a colour: [r, g, b], [r, g, b, a] or \"#rrggbb\"",
        _ => "see `flint script api`",
    }
}

/// One call in a file.
#[derive(Debug, Clone)]
pub(super) struct CallSite {
    pub(super) name: String,
    /// `m` of `m::f()`.
    pub(super) namespace: Option<String>,
    pub(super) method: bool,
    /// Each argument's literal kind, or `None` where it isn't a literal.
    pub(super) args: Vec<Option<Lit>>,
    /// Each argument's text, where it is a plain string literal: what a
    /// [`NAMED_ARGS`] function's name is checked from.
    pub(super) strs: Vec<Option<String>>,
    /// Each key given a plain string literal in a map literal it passes.
    pub(super) opts: Vec<(String, String)>,
    /// The function it is in; `None` at the top level.
    pub(super) within: Option<String>,
    pub(super) line: usize,
    pub(super) col: usize,
}

#[derive(Debug, Clone)]
pub(super) struct Import {
    /// The module's path, when it is a string literal.
    pub(super) path: Option<String>,
    pub(super) alias: String,
    pub(super) line: usize,
    pub(super) col: usize,
}

/// What a walk of a file saw.
#[derive(Debug, Default)]
pub(super) struct Seen {
    pub(super) calls: Vec<CallSite>,
    pub(super) imports: Vec<Import>,
    /// Every variable and parameter name: one may hold a function pointer.
    pub(super) vars: BTreeSet<String>,
    /// Every key of a map literal: `obj.f()` may call a closure there.
    pub(super) map_keys: BTreeSet<String>,
    /// Every string literal: a function may be named in one (`Fn("f")`).
    pub(super) strings: BTreeSet<String>,
    /// For each function, the plain calls in it, for the per-frame set.
    pub(super) calls_from: BTreeMap<String, BTreeSet<String>>,
}

/// Walk `stmts`, the body of `within` (or the top level).
pub(super) fn collect(stmts: &[Stmt], within: Option<&str>, seen: &mut Seen) {
    for stmt in stmts {
        stmt.walk(&mut Vec::new(), &mut |nodes: &[ASTNode]| {
            visit(nodes, within, seen)
        });
    }
}

pub(super) fn visit(nodes: &[ASTNode], within: Option<&str>, seen: &mut Seen) -> bool {
    let Some(node) = nodes.last() else {
        return true;
    };
    match node {
        ASTNode::Stmt(Stmt::FnCall(x, pos)) => call(x, *pos, false, within, seen),
        ASTNode::Expr(Expr::FnCall(x, pos)) => call(x, *pos, false, within, seen),
        ASTNode::Expr(Expr::MethodCall(x, pos)) => {
            call(x, *pos, true, within, seen);
            // Rhai's walk doesn't go into a method call's arguments
            for arg in x.args.iter() {
                arg.walk(&mut Vec::new(), &mut |nodes: &[ASTNode]| {
                    visit(nodes, within, seen)
                });
            }
        }
        ASTNode::Stmt(Stmt::Var(x, ..)) => {
            seen.vars.insert(x.0.name.to_string());
        }
        ASTNode::Stmt(Stmt::For(x, ..)) => {
            seen.vars.insert(x.0.name.to_string());
            if let Some(counter) = &x.1 {
                seen.vars.insert(counter.name.to_string());
            }
        }
        ASTNode::Stmt(Stmt::Import(x, pos)) => {
            let path = match &x.0 {
                Expr::StringConstant(s, _) => Some(s.to_string()),
                _ => None,
            };
            let (line, col) = place(*pos);
            seen.imports.push(Import {
                path,
                alias: x.1.name.to_string(),
                line,
                col,
            });
        }
        ASTNode::Expr(Expr::Map(x, _)) => {
            for (key, _) in x.0.iter() {
                seen.map_keys.insert(key.name.to_string());
            }
        }
        ASTNode::Expr(Expr::StringConstant(s, _)) => {
            seen.strings.insert(s.to_string());
        }
        _ => {}
    }
    true
}

/// Declared functions with an argument naming something the engine knows,
/// so a literal that names nothing fails the check where it would fail the
/// call at run time: the function, the argument's index and what is wrong
/// with a name (#853).
type NameProblem = fn(&str) -> Option<String>;
pub(super) const NAMED_ARGS: &[(&str, usize, NameProblem)] = &[("set_post", 0, |key| {
    use flint_schema::post_effects;
    post_effects::param(key)
        .is_none()
        .then(|| post_effects::unknown_key(key))
})];

pub(super) fn place(pos: rhai::Position) -> (usize, usize) {
    (pos.line().unwrap_or(1), pos.position().unwrap_or(1))
}

pub(super) fn call(
    x: &FnCallExpr,
    pos: rhai::Position,
    method: bool,
    within: Option<&str>,
    seen: &mut Seen,
) {
    let name = x.name.as_str();
    // Operators, and the parser's own names (`anon$...`)
    if x.is_operator_call()
        || name.contains('$')
        || !name.starts_with(|c: char| c.is_alphabetic() || c == '_')
    {
        return;
    }
    let namespace = (!x.namespace.is_empty()).then(|| x.namespace.root().to_string());
    if namespace.is_none() && !method {
        if let Some(f) = within {
            seen.calls_from
                .entry(f.to_string())
                .or_default()
                .insert(name.to_string());
        }
    }
    let (line, col) = place(pos);
    seen.calls.push(CallSite {
        name: name.to_string(),
        namespace,
        method,
        args: x.args.iter().map(Lit::of).collect(),
        strs: x
            .args
            .iter()
            .map(|e| match e {
                Expr::StringConstant(s, _) => Some(s.to_string()),
                _ => None,
            })
            .collect(),
        opts: x
            .args
            .iter()
            .filter_map(|e| match e {
                Expr::Map(map, _) => Some(map.0.iter()),
                _ => None,
            })
            .flatten()
            .filter_map(|(key, value)| match value {
                Expr::StringConstant(s, _) => Some((key.name.to_string(), s.to_string())),
                _ => None,
            })
            .collect(),
        within: within.map(str::to_string),
        line,
        col,
    });
}

/// The per-frame callbacks and every function of the file they call.
pub(super) fn per_frame_fns(seen: &Seen) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = PER_FRAME.iter().map(|s| s.to_string()).collect();
    let mut todo: Vec<String> = out.iter().cloned().collect();
    while let Some(f) = todo.pop() {
        for callee in seen.calls_from.get(&f).into_iter().flatten() {
            if out.insert(callee.clone()) {
                todo.push(callee.clone());
            }
        }
    }
    out
}
