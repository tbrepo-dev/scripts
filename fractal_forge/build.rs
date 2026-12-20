//! Translates the fractal / material functions of fractal.wgsl into Rust, so the CPU renderer always draws exactly
//! the shape and surface the GPU does. Floats become f64. Output: $OUT_DIR/shader_cpu.rs

use naga::{
    BinaryOperator as B, Block, Expression as E, Function, Handle, Literal, MathFunction as M, Module, RelationalFunction, ScalarKind as K, Statement as S, SwizzleComponent, Type, TypeInner as T, UnaryOperator, VectorSize,
};
use std::collections::BTreeSet;
use std::fmt::Write;

/// functions the CPU renderer calls directly; everything they use comes along
const ROOTS: &[&str] = &["scene", "eval_material", "curvature", "background", "env_sample", "fog_active", "fog_apply", "fog_apply_zd", "light_volumes", "radiance", "path_trace", "rand2", "bsdf_eval", "bsdf_sample"];

/// puts the app icon into the .exe (Explorer, taskbar, shortcuts)
fn exe_icon() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let kits = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let rc = std::fs::read_dir(kits).ok().and_then(|d| d.flatten().map(|e| e.path().join(r"x64\rc.exe")).filter(|p| p.exists()).max());
    let Some(rc) = rc else {
        println!("cargo:warning=rc.exe not found: the exe gets no icon");
        return;
    };
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let ico = std::env::current_dir().unwrap().join("assets/icon.ico").display().to_string().replace('\\', "/");
    std::fs::write(out.join("icon.rc"), format!("1 ICON \"{ico}\"\n")).unwrap();
    let res = out.join("icon.res");
    assert!(std::process::Command::new(rc).arg("/nologo").arg("/fo").arg(&res).arg(out.join("icon.rc")).status().unwrap().success(), "rc.exe failed");
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

fn main() {
    exe_icon();
    println!("cargo:rerun-if-changed=src/shaders/fractal.wgsl");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=FF_WGSL");
    let file = std::env::var("FF_WGSL").unwrap_or("src/shaders/fractal.wgsl".into());   // try out a changed shader
    let src = std::fs::read_to_string(file).unwrap();
    let module = match naga::front::wgsl::parse_str(&src) {
        Ok(m) => m,
        // the app reports shader errors itself with a better message
        Err(e) => panic!("fractal.wgsl: {}", e.emit_to_string(&src)),
    };
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).expect("fractal.wgsl is not valid");

    let mut want: Vec<Handle<Function>> = Vec::new();
    for r in ROOTS {
        want.push(module.functions.iter().find(|(_, f)| f.name.as_deref() == Some(r)).unwrap_or_else(|| panic!("no shader function {r}")).0);
    }
    let mut seen = BTreeSet::new();
    while let Some(h) = want.pop() {
        if seen.insert(h.index()) {
            calls(&module.functions[h].body, &mut want);
        }
    }

    let mut o = String::new();
    // structs
    for (_, t) in module.types.iter() {
        if let T::Struct { members, .. } = &t.inner {
            let Some(name) = &t.name else { continue };
            let copy = if name == "U" { "#[derive(Clone)]" } else { "#[derive(Clone, Copy)]" };
            writeln!(o, "{copy}\npub struct {name} {{").unwrap();
            for m in members {
                writeln!(o, "    pub {}: {},", ident(m.name.as_ref().unwrap()), ty(&module, m.ty)).unwrap();
            }
            writeln!(o, "}}").unwrap();
            if name == "U" {
                // every member is a vec4 or an array of them
                writeln!(o, "impl U {{\n    pub fn from_vec4s(v: &[[f32; 4]]) -> U {{\n        let mut i = 0;\n        let mut n = || {{ i += 1; let q = v[i - 1]; DVec4::new(q[0] as f64, q[1] as f64, q[2] as f64, q[3] as f64) }};\n        U {{").unwrap();
                for m in members {
                    let e = match module.types[m.ty].inner {
                        T::Array { .. } => "std::array::from_fn(|_| n())",
                        _ => "n()",
                    };
                    writeln!(o, "            {}: {e},", ident(m.name.as_ref().unwrap())).unwrap();
                }
                writeln!(o, "        }}\n    }}\n}}").unwrap();
            }
        }
    }
    // private globals live in the per-thread context
    let mut fields = String::new();
    let mut inits = String::new();
    for (_, g) in module.global_variables.iter() {
        if g.space == naga::AddressSpace::Private {
            let n = ident(g.name.as_ref().unwrap());
            writeln!(fields, "    pub {n}: {},", ty(&module, g.ty)).unwrap();
            let v = g.init.map(|h| konst(&module, h)).unwrap_or_else(|| zero(&module, g.ty));
            writeln!(inits, "            {n}: {v},").unwrap();
        }
    }
    writeln!(o, "pub struct Ctx<'a> {{\n    pub u: &'a U,\n    pub tex: &'a Textures,\n{fields}}}").unwrap();
    writeln!(o, "impl<'a> Ctx<'a> {{\n    pub fn new(u: &'a U, tex: &'a Textures) -> Self {{\n        Ctx {{\n            u,\n            tex,\n{inits}        }}\n    }}\n}}").unwrap();

    for (h, f) in module.functions.iter() {
        if seen.contains(&h.index()) {
            Gen { m: &module, f, info: &info[h], lid: 0 }.function(&mut o);
        }
    }
    let out = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("shader_cpu.rs");
    std::fs::write(out, o).unwrap();
}

fn calls(b: &Block, out: &mut Vec<Handle<Function>>) {
    for s in b.iter() {
        match s {
            S::Block(b) => calls(b, out),
            S::If { accept, reject, .. } => { calls(accept, out); calls(reject, out); }
            S::Loop { body, continuing, .. } => { calls(body, out); calls(continuing, out); }
            S::Switch { cases, .. } => for c in cases { calls(&c.body, out); },
            S::Call { function, .. } => out.push(*function),
            _ => {}
        }
    }
}

fn ident(s: &str) -> String {
    match s {
        "box" | "fn" | "in" | "loop" | "match" | "mod" | "move" | "ref" | "type" | "use" | "where" | "final" | "priv" | "abs" | "gen" => format!("{s}_"),
        _ => s.to_string(),
    }
}
fn n(s: VectorSize) -> usize { s as usize }
fn scalar(k: K) -> &'static str {
    match k { K::Float | K::AbstractFloat => "f64", K::Sint | K::AbstractInt => "i32", K::Uint => "u32", K::Bool => "bool" }
}
fn vecname(k: K, s: usize) -> String {
    format!("{}Vec{s}", match k { K::Float | K::AbstractFloat => "D", K::Sint | K::AbstractInt => "I", K::Uint => "U", K::Bool => "B" })
}
fn ty_inner(m: &Module, t: &T) -> String {
    match t {
        T::Scalar(s) => scalar(s.kind).into(),
        T::Vector { size, scalar } => vecname(scalar.kind, n(*size)),
        T::Matrix { columns, .. } => format!("DMat{}", n(*columns)),
        T::Array { base, size, .. } => match size {
            naga::ArraySize::Constant(c) => format!("[{}; {}]", ty(m, *base), c),
            _ => panic!("runtime array"),
        },
        x => panic!("type {x:?}"),
    }
}
fn ty(m: &Module, h: Handle<Type>) -> String {
    match &m.types[h] {
        Type { name: Some(n), inner: T::Struct { .. } } => n.clone(),
        t => ty_inner(m, &t.inner),
    }
}
fn zero(m: &Module, h: Handle<Type>) -> String {
    match &m.types[h].inner {
        T::Scalar(s) => match s.kind { K::Bool => "false".into(), K::Float | K::AbstractFloat => "0.0".into(), _ => "0".into() },
        T::Vector { scalar: s, .. } if s.kind == K::Bool => format!("{}::FALSE", ty(m, h)),
        T::Array { base, size: naga::ArraySize::Constant(c), .. } => format!("[{}; {c}]", zero(m, *base)),
        T::Struct { members, .. } => {
            let f: Vec<String> = members.iter().map(|x| format!("{}: {}", ident(x.name.as_ref().unwrap()), zero(m, x.ty))).collect();
            format!("{} {{ {} }}", m.types[h].name.as_ref().unwrap(), f.join(", "))
        }
        _ => format!("{}::ZERO", ty(m, h)),
    }
}
fn lit(l: &Literal) -> String {
    match l {
        // shortest text of the f32 = the decimal written in the shader, now at full precision
        Literal::F32(v) => format!("{v:?}f64"),
        Literal::F64(v) | Literal::AbstractFloat(v) => format!("{v:?}f64"),
        Literal::U32(v) => format!("{v}u32"),
        Literal::I32(v) => format!("({v}i32)"),
        Literal::AbstractInt(v) => format!("({v}i32)"),
        Literal::Bool(v) => format!("{v}"),
        x => panic!("literal {x:?}"),
    }
}
fn compose(m: &Module, t: Handle<Type>, parts: Vec<(String, usize)>) -> String {
    match &m.types[t].inner {
        T::Vector { size, .. } => {
            let name = ty(m, t);
            if parts.len() == n(*size) { return format!("{name}::new({})", parts.into_iter().map(|p| p.0).collect::<Vec<_>>().join(", ")); }
            // a mix of scalars and smaller vectors
            let mut v = Vec::new();
            for (p, k) in parts {
                if k == 1 { v.push(p); } else { for c in ["x", "y", "z", "w"].iter().take(k) { v.push(format!("{p}.{c}")); } }
            }
            format!("{name}::new({})", v.join(", "))
        }
        T::Matrix { .. } => format!("{}::from_cols({})", ty(m, t), parts.into_iter().map(|p| p.0).collect::<Vec<_>>().join(", ")),
        T::Array { .. } => format!("[{}]", parts.into_iter().map(|p| p.0).collect::<Vec<_>>().join(", ")),
        T::Struct { members, .. } => {
            let f: Vec<String> = members.iter().zip(parts).map(|(x, p)| format!("{}: {}", ident(x.name.as_ref().unwrap()), p.0)).collect();
            format!("{} {{ {} }}", m.types[t].name.as_ref().unwrap(), f.join(", "))
        }
        x => panic!("compose {x:?}"),
    }
}
fn konst(m: &Module, h: Handle<E>) -> String {
    match &m.global_expressions[h] {
        E::Literal(l) => lit(l),
        E::ZeroValue(t) => zero(m, *t),
        E::Constant(c) => konst(m, m.constants[*c].init),
        E::Compose { ty: t, components } => compose(m, *t, components.iter().map(|&c| (konst(m, c), 1)).collect()),
        E::Splat { size, value } => format!("DVec{}::splat({})", n(*size), konst(m, *value)),
        x => panic!("constant {x:?}"),
    }
}

struct Gen<'a> {
    m: &'a Module,
    f: &'a Function,
    info: &'a naga::valid::FunctionInfo,
    lid: usize,
}
impl Gen<'_> {
    fn t(&self, h: Handle<E>) -> &T { self.info[h].ty.inner_with(&self.m.types) }
    fn float(&self, h: Handle<E>) -> bool { matches!(self.t(h).scalar_kind(), Some(K::Float)) }
    fn width(&self, h: Handle<E>) -> usize { if let T::Vector { size, .. } = self.t(h) { n(*size) } else { 1 } }

    fn function(&mut self, o: &mut String) {
        let args: Vec<String> = self.f.arguments.iter().enumerate().map(|(i, a)| format!("a{i}: {}", ty(self.m, a.ty))).collect();
        let ret = self.f.result.as_ref().map(|r| format!(" -> {}", ty(self.m, r.ty))).unwrap_or_default();
        writeln!(o, "pub fn {}(c: &mut Ctx, {}){ret} {{", ident(self.f.name.as_ref().unwrap()), args.join(", ")).unwrap();
        for (h, v) in self.f.local_variables.iter() {
            let init = v.init.map(|e| self.ex(e)).unwrap_or_else(|| zero(self.m, v.ty));
            writeln!(o, "    let mut l{}: {} = {init};", h.index(), ty(self.m, v.ty)).unwrap();
        }
        let body = &self.f.body;
        self.block(body, o, None);
        writeln!(o, "}}").unwrap();
    }

    /// `lp` = id of the enclosing loop, None outside loops
    fn block(&mut self, b: &Block, o: &mut String, lp: Option<usize>) {
        for s in b.iter() {
            match s {
                S::Emit(r) => for h in r.clone() {
                    if matches!(self.t(h), T::Pointer { .. } | T::ValuePointer { .. }) { continue; }
                    let e = self.make(h);
                    writeln!(o, "let e{} = {e};", h.index()).unwrap();
                },
                S::Block(b) => { o.push_str("{\n"); self.block(b, o, lp); o.push_str("}\n"); }
                S::If { condition, accept, reject } => {
                    writeln!(o, "if {} {{", self.ex(*condition)).unwrap();
                    self.block(accept, o, lp);
                    if !reject.is_empty() { o.push_str("} else {\n"); self.block(reject, o, lp); }
                    o.push_str("}\n");
                }
                S::Loop { body, continuing, break_if } => {
                    self.lid += 1;
                    let id = self.lid;
                    writeln!(o, "'o{id}: loop {{ 'i{id}: {{").unwrap();
                    self.block(body, o, Some(id));
                    o.push_str("}\n");
                    self.block(continuing, o, Some(id));
                    if let Some(c) = break_if { writeln!(o, "if {} {{ break 'o{id}; }}", self.ex(*c)).unwrap(); }
                    o.push_str("}\n");
                }
                S::Break => writeln!(o, "break 'o{};", lp.unwrap()).unwrap(),
                S::Continue => writeln!(o, "break 'i{};", lp.unwrap()).unwrap(),
                S::Return { value } => match value {
                    Some(v) => writeln!(o, "return {};", self.ex(*v)).unwrap(),
                    None => o.push_str("return;\n"),
                },
                S::Store { pointer, value } => writeln!(o, "{} = {};", self.place(*pointer), self.ex(*value)).unwrap(),
                S::Call { function, arguments, result } => {
                    let a: Vec<String> = arguments.iter().map(|&a| self.ex(a)).collect();
                    if let Some(r) = result { write!(o, "let e{} = ", r.index()).unwrap(); }
                    writeln!(o, "{}(c, {});", ident(self.m.functions[*function].name.as_ref().unwrap()), a.join(", ")).unwrap();
                }
                x => panic!("statement {x:?}"),
            }
        }
    }

    /// what a pointer expression points at, as a Rust place
    fn place(&self, h: Handle<E>) -> String {
        match &self.f.expressions[h] {
            E::LocalVariable(l) => format!("l{}", l.index()),
            E::GlobalVariable(g) => format!("c.{}", ident(self.m.global_variables[*g].name.as_ref().unwrap())),
            E::Access { base, index } => format!("{}[({}) as usize]", self.place(*base), self.ex(*index)),
            E::AccessIndex { base, index } => {
                let inner = match self.t(*base) {
                    T::Pointer { base, .. } => &self.m.types[*base].inner,
                    x => panic!("place {x:?}"),
                };
                format!("{}{}", self.place(*base), Self::field(inner, *index))
            }
            x => panic!("place {x:?}"),
        }
    }
    fn field(t: &T, i: u32) -> String {
        match t {
            T::Vector { .. } => format!(".{}", ["x", "y", "z", "w"][i as usize]),
            T::Struct { members, .. } => format!(".{}", ident(members[i as usize].name.as_ref().unwrap())),
            T::Matrix { .. } => format!(".{}", ["x_axis", "y_axis", "z_axis", "w_axis"][i as usize]),
            _ => format!("[{i}]"),
        }
    }

    /// reference to an expression: its let binding, or the value itself for those that are never emitted
    fn ex(&self, h: Handle<E>) -> String {
        match &self.f.expressions[h] {
            E::Literal(l) => lit(l),
            E::Constant(c) => konst(self.m, self.m.constants[*c].init),
            E::ZeroValue(t) => zero(self.m, *t),
            E::FunctionArgument(i) => format!("a{i}"),
            _ if self.is_const(h) => self.make(h),
            _ => format!("e{}", h.index()),
        }
    }
    fn is_const(&self, h: Handle<E>) -> bool {
        match &self.f.expressions[h] {
            E::Literal(_) | E::Constant(_) | E::ZeroValue(_) => true,
            E::Compose { components, .. } => components.iter().all(|&c| self.is_const(c)),
            E::Splat { value, .. } => self.is_const(*value),
            _ => false,
        }
    }

    fn make(&self, h: Handle<E>) -> String {
        match &self.f.expressions[h] {
            E::Compose { ty: t, components } => compose(self.m, *t, components.iter().map(|&c| (self.ex(c), self.width(c))).collect()),
            E::Splat { size, value } => {
                let k = self.t(*value).scalar_kind().unwrap();
                format!("{}::splat({})", vecname(k, n(*size)), self.ex(*value))
            }
            E::Access { base, index } => format!("{}[({}) as usize]", self.ex(*base), self.ex(*index)),
            E::AccessIndex { base, index } => format!("{}{}", self.ex(*base), Self::field(self.t(*base), *index)),
            E::Swizzle { size, vector, pattern } => {
                let v = self.ex(*vector);
                let k = self.t(*vector).scalar_kind().unwrap();
                let c: Vec<String> = pattern.iter().take(n(*size)).map(|p| format!("{v}.{}", match p { SwizzleComponent::X => "x", SwizzleComponent::Y => "y", SwizzleComponent::Z => "z", SwizzleComponent::W => "w" })).collect();
                format!("{}::new({})", vecname(k, n(*size)), c.join(", "))
            }
            E::Load { pointer } => self.place(*pointer),
            E::ImageSample { image, coordinate, level: naga::SampleLevel::Exact(l), .. } => {
                let E::GlobalVariable(g) = &self.f.expressions[*image] else { panic!("image") };
                format!("c.tex.{}.sample({}, {})", self.m.global_variables[*g].name.as_ref().unwrap(), self.ex(*coordinate), self.ex(*l))
            }
            E::Unary { op, expr } => match op {
                UnaryOperator::Negate => format!("-{}", self.ex(*expr)),
                _ => format!("!{}", self.ex(*expr)),
            },
            E::Binary { op, left, right } => {
                let (a, b) = (self.ex(*left), self.ex(*right));
                let vec = self.width(*left) > 1;
                let cmp = |s: &str, v: &str| if vec { format!("{a}.{v}({b})") } else { format!("{a} {s} {b}") };
                match op {
                    B::Add => format!("{a} + {b}"),
                    B::Subtract => format!("{a} - {b}"),
                    B::Multiply => format!("{a} * {b}"),
                    B::Divide => format!("{a} / {b}"),
                    B::Modulo => format!("{a} % {b}"),
                    B::Equal => cmp("==", "cmpeq"),
                    B::NotEqual => cmp("!=", "cmpne"),
                    B::Less => cmp("<", "cmplt"),
                    B::LessEqual => cmp("<=", "cmple"),
                    B::Greater => cmp(">", "cmpgt"),
                    B::GreaterEqual => cmp(">=", "cmpge"),
                    B::And => format!("{a} & {b}"),
                    B::ExclusiveOr => format!("{a} ^ {b}"),
                    B::InclusiveOr => format!("{a} | {b}"),
                    B::LogicalAnd => format!("{a} && {b}"),
                    B::LogicalOr => format!("{a} || {b}"),
                    B::ShiftLeft => format!("{a} << {b}"),
                    B::ShiftRight => format!("{a} >> {b}"),
                }
            }
            E::Select { condition, accept, reject } => {
                let (c, a, b) = (self.ex(*condition), self.ex(*accept), self.ex(*reject));
                if self.width(*condition) > 1 { format!("{}::select({c}, {a}, {b})", ty_inner(self.m, self.t(*accept))) } else { format!("if {c} {{ {a} }} else {{ {b} }}") }
            }
            E::Relational { fun, argument } => match fun {
                RelationalFunction::All => format!("{}.all()", self.ex(*argument)),
                RelationalFunction::Any => format!("{}.any()", self.ex(*argument)),
                x => panic!("relational {x:?}"),
            },
            E::Math { fun, arg, arg1, arg2, .. } => {
                let a = self.ex(*arg);
                let b = arg1.map(|x| self.ex(x)).unwrap_or_default();
                let d = arg2.map(|x| self.ex(x)).unwrap_or_default();
                if !self.float(*arg) {
                    return match fun {
                        M::Abs => format!("{a}.abs()"),
                        M::Min => format!("{a}.min({b})"),
                        M::Max => format!("{a}.max({b})"),
                        M::Clamp => format!("{a}.max({b}).min({d})"),
                        x => panic!("int math {x:?}"),
                    };
                }
                let f = match fun {
                    M::Abs => "f64::abs", M::Cos => "f64::cos", M::Sin => "f64::sin", M::Tan => "f64::tan", M::Acos => "f64::acos", M::Asin => "f64::asin", M::Atan => "f64::atan",
                    M::Ceil => "f64::ceil", M::Floor => "f64::floor", M::Round => "f64::round_ties_even", M::Trunc => "f64::trunc",
                    M::Exp => "f64::exp", M::Exp2 => "f64::exp2", M::Log => "f64::ln", M::Log2 => "f64::log2", M::Sqrt => "f64::sqrt",
                    M::Fract => "(|x: f64| x - x.floor())", M::InverseSqrt => "(|x: f64| 1.0 / x.sqrt())", M::Saturate => "(|x: f64| x.max(0.0).min(1.0))",
                    M::Sign => "(|x: f64| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 })",
                    _ => "",
                };
                if !f.is_empty() { return format!("{a}.vmap({f})"); }
                match fun {
                    M::Min => format!("{a}.vzip({b}, f64::min)"),
                    M::Max => format!("{a}.vzip({b}, f64::max)"),
                    M::Atan2 => format!("{a}.vzip({b}, f64::atan2)"),
                    M::Pow => format!("{a}.vzip({b}, powr)"),
                    M::Step => format!("{a}.vzip({b}, |e, x| if x < e {{ 0.0 }} else {{ 1.0 }})"),
                    M::Clamp => format!("{a}.vzip({b}, f64::max).vzip({d}, f64::min)"),
                    M::Mix => if self.width(*arg) > 1 && self.width(arg2.unwrap()) == 1 { format!("{a} + ({b} - {a}) * {d}") } else { format!("{a} + ({b} - {a}) * {d}") },
                    M::SmoothStep => format!("smoothstep({a}, {b}, {d})"),
                    M::Dot => format!("{a}.dot({b})"),
                    M::Cross => format!("{a}.cross({b})"),
                    M::Length => if self.width(*arg) > 1 { format!("{a}.length()") } else { format!("{a}.abs()") },
                    M::Distance => format!("({a} - {b}).length()"),
                    M::Normalize => format!("{a}.normalize()"),
                    M::Reflect => format!("reflect({a}, {b})"),
                    M::Refract => format!("refract({a}, {b}, {d})"),
                    x => panic!("math {x:?}"),
                }
            }
            E::As { expr, kind, convert } => {
                let a = self.ex(*expr);
                let from = self.t(*expr).scalar_kind().unwrap();
                let w = self.width(*expr);
                if convert.is_none() { assert!(from != K::Float && *kind != K::Float, "float bitcast"); }
                if w == 1 {
                    if from == K::Bool { format!("({a} as i32) as {}", scalar(*kind)) } else { format!("{a} as {}", scalar(*kind)) }
                } else {
                    format!("{a}.as_{}()", vecname(*kind, w).to_lowercase())
                }
            }
            x => panic!("expression {x:?}"),
        }
    }
}
