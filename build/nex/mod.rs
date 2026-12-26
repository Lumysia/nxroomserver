mod descriptors;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

const NEX_VERSION: u32 = 40000;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Name(String),
    Number(u64),
    Text(String),
    Symbol(char),
}

fn tokens(source: &str) -> Vec<Token> {
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '/' && chars.get(i + 1) == Some(&'/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2;
        } else if c == '"' {
            let end = (i + 1..chars.len())
                .find(|&j| chars[j] == '"')
                .expect("unterminated string");
            out.push(Token::Text(chars[i + 1..end].iter().collect()));
            i = end + 1;
        } else if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            let value = match text.strip_prefix("0x") {
                Some(hex) => u64::from_str_radix(hex, 16),
                None => text.parse(),
            };
            out.push(Token::Number(value.expect("number")));
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Token::Name(chars[start..i].iter().collect()));
        } else {
            out.push(Token::Symbol(c));
            i += 1;
        }
    }
    out
}

#[derive(Debug, Clone)]
struct Type {
    name: String,
    args: Vec<Type>,
}

#[derive(Debug, Clone)]
enum Constant {
    Number(u64),
    Text(String),
    Flag(bool),
    List(Vec<Constant>),
    Empty,
}

#[derive(Debug, Clone)]
struct Field {
    kind: Type,
    name: String,
    default: Option<Constant>,
    revision: u8,
}

#[derive(Debug)]
struct Structure {
    name: String,
    parent: Option<String>,
    fields: Vec<Field>,
}

#[derive(Debug)]
struct Method {
    id: u32,
    name: String,
    shape: Option<(Vec<Field>, Vec<Field>)>,
}

#[derive(Debug)]
struct Protocol {
    name: String,
    id: Option<u16>,
    parent: Option<String>,
    methods: Vec<Method>,
}

#[derive(Default)]
struct Definitions {
    imports: Vec<String>,
    structures: Vec<Structure>,
    protocols: Vec<Protocol>,
    enums: Vec<(String, Vec<(String, u64)>)>,
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn next(&mut self) -> Token {
        let token = self.tokens.get(self.at).cloned().expect("unexpected end");
        self.at += 1;
        token
    }

    fn name(&mut self) -> String {
        match self.next() {
            Token::Name(name) => name,
            other => panic!("expected a name, found {other:?}"),
        }
    }

    fn number(&mut self) -> u64 {
        match self.next() {
            Token::Number(value) => value,
            other => panic!("expected a number, found {other:?}"),
        }
    }

    fn symbol(&mut self, symbol: char) {
        let token = self.next();
        assert_eq!(token, Token::Symbol(symbol), "at token {}", self.at);
    }

    fn at_symbol(&self, symbol: char) -> bool {
        self.peek() == Some(&Token::Symbol(symbol))
    }

    fn take_symbol(&mut self, symbol: char) -> bool {
        let found = self.at_symbol(symbol);
        if found {
            self.at += 1;
        }
        found
    }

    fn at_name(&self, name: &str) -> bool {
        matches!(self.peek(), Some(Token::Name(n)) if n == name)
    }

    fn file(&mut self, into: &mut Definitions) {
        while self.peek().is_some() {
            match self.name().as_str() {
                "import" => {
                    let name = self.name();
                    into.imports.push(name);
                    self.symbol(';');
                }
                "protocol" => into.protocols.push(self.protocol()),
                "struct" => into.structures.push(self.structure()),
                "enum" => into.enums.push(self.enumeration()),
                other => panic!("unexpected {other}"),
            }
        }
    }

    fn protocol(&mut self) -> Protocol {
        let name = self.name();
        self.symbol(':');
        let (id, parent) = match self.next() {
            Token::Number(id) => (Some(id as u16), None),
            Token::Name(parent) => (None, Some(parent)),
            other => panic!("unexpected {other:?}"),
        };
        self.symbol('{');
        let mut methods = Vec::new();
        let mut previous = 0;
        while !self.take_symbol('}') {
            match self.name().as_str() {
                "set" => {
                    self.name();
                    self.symbol(';');
                }
                "method" => {
                    let id = if self.take_symbol('(') {
                        let id = self.number() as u32;
                        self.symbol(')');
                        id
                    } else {
                        previous + 1
                    };
                    previous = id;
                    let name = self.name();
                    let shape = if self.take_symbol(';') {
                        None
                    } else {
                        self.symbol('(');
                        let mut request = Vec::new();
                        while !self.take_symbol(')') {
                            request.push(self.field(0));
                            self.take_symbol(',');
                        }
                        self.symbol('{');
                        let mut response = Vec::new();
                        while !self.take_symbol('}') {
                            response.push(self.field(0));
                            self.symbol(';');
                        }
                        Some((request, response))
                    };
                    methods.push(Method { id, name, shape });
                }
                other => panic!("unexpected {other} in protocol {name}"),
            }
        }
        Protocol {
            name,
            id,
            parent,
            methods,
        }
    }

    fn kind(&mut self) -> Type {
        let name = self.name();
        let mut args = Vec::new();
        if self.take_symbol('<') {
            loop {
                args.push(self.kind());
                if !self.take_symbol(',') {
                    break;
                }
            }
            self.symbol('>');
        }
        Type { name, args }
    }

    fn field(&mut self, revision: u8) -> Field {
        let kind = self.kind();
        let name = self.name();
        let default = self.take_symbol('=').then(|| self.constant());
        Field {
            kind,
            name,
            default,
            revision,
        }
    }

    fn constant(&mut self) -> Constant {
        match self.next() {
            Token::Number(value) => Constant::Number(value),
            Token::Text(text) => Constant::Text(text),
            Token::Name(name) => match name.as_str() {
                "true" => Constant::Flag(true),
                "false" => Constant::Flag(false),
                "never" => Constant::Number(0),
                "future" => Constant::Number(671_076_024_059),
                other => panic!("unknown constant {other}"),
            },
            Token::Symbol('[') => {
                let mut items = Vec::new();
                while !self.take_symbol(']') {
                    items.push(self.constant());
                    self.take_symbol(',');
                }
                Constant::List(items)
            }
            Token::Symbol('{') => {
                self.symbol('}');
                Constant::Empty
            }
            other => panic!("unexpected constant {other:?}"),
        }
    }

    fn structure(&mut self) -> Structure {
        let name = self.name();
        let parent = self.take_symbol(':').then(|| self.name());
        let mut fields = Vec::new();
        self.body(true, 0, &mut fields);
        Structure {
            name,
            parent,
            fields,
        }
    }

    fn body(&mut self, live: bool, revision: u8, fields: &mut Vec<Field>) {
        self.symbol('{');
        while !self.take_symbol('}') {
            if self.at_name("nex") {
                self.name();
                let minimum = self.number() as u32;
                let maximum = self.take_symbol('-').then(|| self.number() as u32);
                let on = NEX_VERSION >= minimum && maximum.is_none_or(|m| NEX_VERSION < m);
                self.body(live && on, revision, fields);
            } else if self.at_name("revision") {
                self.name();
                let wanted = self.number() as u8;
                self.body(live, wanted, fields);
            } else {
                let field = self.field(revision);
                self.symbol(';');
                if live {
                    fields.push(field);
                }
            }
        }
    }

    fn enumeration(&mut self) -> (String, Vec<(String, u64)>) {
        let name = self.name();
        self.symbol('{');
        let mut values = Vec::new();
        while !self.take_symbol('}') {
            let key = self.name();
            self.symbol('=');
            values.push((key, self.number()));
            self.take_symbol(',');
        }
        (name, values)
    }
}

fn snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            let previous = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            if previous.is_ascii_lowercase() || (previous.is_ascii_uppercase() && next_lower) {
                out.push('_');
            }
        }
        out.push(c.to_ascii_lowercase());
    }
    out.replace("__", "_")
}

fn ident(name: &str) -> String {
    const KEYWORDS: [&str; 12] = [
        "type", "ref", "match", "self", "move", "use", "in", "loop", "mod", "where", "box", "fn",
    ];
    if name == "self" {
        "this".into()
    } else if KEYWORDS.contains(&name) {
        format!("r#{name}")
    } else {
        name.into()
    }
}

fn rust_type(kind: &Type) -> String {
    match kind.name.as_str() {
        "uint8" => "u8".into(),
        "uint16" => "u16".into(),
        "uint32" | "result" => "u32".into(),
        "uint64" | "pid" | "datetime" => "u64".into(),
        "sint8" => "i8".into(),
        "sint16" => "i16".into(),
        "sint32" => "i32".into(),
        "sint64" => "i64".into(),
        "float" => "f32".into(),
        "double" => "f64".into(),
        "bool" => "bool".into(),
        "string" | "stationurl" => "String".into(),
        "buffer" | "qbuffer" => "Vec<u8>".into(),
        "anydata" => "AnyData".into(),
        "variant" => "Variant".into(),
        "list" => format!("Vec<{}>", rust_type(&kind.args[0])),
        "map" => format!(
            "Vec<({}, {})>",
            rust_type(&kind.args[0]),
            rust_type(&kind.args[1])
        ),
        other => other.into(),
    }
}

fn read_expr(kind: &Type) -> String {
    match kind.name.as_str() {
        "uint8" => "r.u8()?".into(),
        "uint16" => "r.u16()?".into(),
        "uint32" | "result" => "r.u32()?".into(),
        "uint64" | "datetime" => "r.u64()?".into(),
        "pid" => "r.pid()?".into(),
        "sint8" => "r.u8()? as i8".into(),
        "sint16" => "r.u16()? as i16".into(),
        "sint32" => "r.i32()?".into(),
        "sint64" => "r.i64()?".into(),
        "float" => "f32::from_bits(r.u32()?)".into(),
        "double" => "r.f64()?".into(),
        "bool" => "r.bool()?".into(),
        "string" | "stationurl" => "r.string()?".into(),
        "buffer" => "r.buffer()?.to_vec()".into(),
        "qbuffer" => "r.qbuffer()?.to_vec()".into(),
        "anydata" => "AnyData::read(r)?".into(),
        "variant" => "Variant::read(r)?".into(),
        "list" => format!("r.list(|r| Ok({}))?", read_expr(&kind.args[0])),
        "map" => format!(
            "r.list(|r| Ok(({}, {})))?",
            read_expr(&kind.args[0]),
            read_expr(&kind.args[1])
        ),
        other => format!("{other}::read(r)?"),
    }
}

fn write_stmt(kind: &Type, value: &str) -> String {
    match kind.name.as_str() {
        "uint8" => format!("w.u8(*{value});"),
        "uint16" => format!("w.u16(*{value});"),
        "uint32" | "result" => format!("w.u32(*{value});"),
        "uint64" | "pid" | "datetime" => format!("w.u64(*{value});"),
        "sint8" => format!("w.u8(*{value} as u8);"),
        "sint16" => format!("w.u16(*{value} as u16);"),
        "sint32" => format!("w.i32(*{value});"),
        "sint64" => format!("w.i64(*{value});"),
        "float" => format!("w.u32({value}.to_bits());"),
        "double" => format!("w.f64(*{value});"),
        "bool" => format!("w.bool(*{value});"),
        "string" | "stationurl" => format!("w.string({value});"),
        "buffer" => format!("w.buffer({value});"),
        "qbuffer" => format!("w.qbuffer({value});"),
        "list" => format!(
            "w.list({value}, |w, v| {{ {} }});",
            write_stmt(&kind.args[0], "v")
        ),
        "map" => format!(
            "w.list({value}, |w, v| {{ {} {} }});",
            write_stmt(&kind.args[0], "(&v.0)"),
            write_stmt(&kind.args[1], "(&v.1)")
        ),
        _ => format!("{value}.write(w);"),
    }
}

fn default_expr(field: &Field) -> String {
    fn constant(kind: &Type, value: &Constant) -> String {
        match (kind.name.as_str(), value) {
            ("string" | "stationurl", Constant::Text(text)) => format!("{text:?}.to_string()"),
            ("buffer" | "qbuffer", Constant::Text(text)) => format!("{text:?}.as_bytes().to_vec()"),
            ("list", Constant::List(items)) => format!(
                "vec![{}]",
                items
                    .iter()
                    .map(|item| constant(&kind.args[0], item))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            (_, Constant::Number(value)) => format!("{value} as {}", rust_type(kind)),
            (_, Constant::Flag(value)) => value.to_string(),
            _ => "Default::default()".into(),
        }
    }
    match &field.default {
        Some(value) => constant(&field.kind, value),
        None => "Default::default()".into(),
    }
}

fn structure(out: &mut String, s: &Structure) {
    let name = &s.name;
    writeln!(
        out,
        "#[derive(Debug, Clone, PartialEq)]\npub struct {name} {{"
    )
    .unwrap();
    writeln!(out, "    pub revision: u8,").unwrap();
    if let Some(parent) = &s.parent {
        writeln!(out, "    pub base: {parent},").unwrap();
    }
    for f in &s.fields {
        writeln!(out, "    pub {}: {},", ident(&f.name), rust_type(&f.kind)).unwrap();
    }
    writeln!(
        out,
        "}}\nimpl Default for {name} {{\n    fn default() -> Self {{\n        Self {{"
    )
    .unwrap();
    writeln!(out, "            revision: 0,").unwrap();
    if s.parent.is_some() {
        writeln!(out, "            base: Default::default(),").unwrap();
    }
    for f in &s.fields {
        writeln!(out, "            {}: {},", ident(&f.name), default_expr(f)).unwrap();
    }
    writeln!(out, "        }}\n    }}\n}}").unwrap();
    writeln!(
        out,
        "impl Structure for {name} {{\n    const NAME: &'static str = {name:?};"
    )
    .unwrap();
    writeln!(out, "    fn read(r: &mut Reader) -> Decoded<Self> {{").unwrap();
    if s.parent.is_some() {
        writeln!(out, "        let base = Structure::read(r)?;").unwrap();
    }
    writeln!(
        out,
        "        r.structure(|r, revision| {{\n            let _ = &r;"
    )
    .unwrap();
    writeln!(
        out,
        "            let mut v = Self {{ revision, ..Default::default() }};"
    )
    .unwrap();
    if s.parent.is_some() {
        writeln!(out, "            v.base = base;").unwrap();
    }
    for f in &s.fields {
        let read = read_expr(&f.kind);
        let since = match f.revision {
            0 => String::new(),
            wanted => format!("revision >= {wanted} && "),
        };
        writeln!(
            out,
            "            if {since}!r.is_empty() {{ v.{} = {read}; }}",
            ident(&f.name)
        )
        .unwrap();
    }
    writeln!(out, "            Ok(v)\n        }})\n    }}").unwrap();
    writeln!(out, "    fn write(&self, w: &mut Writer) {{").unwrap();
    if s.parent.is_some() {
        writeln!(out, "        self.base.write(w);").unwrap();
    }
    writeln!(
        out,
        "        w.structure(self.revision, |w| {{\n            let _ = &w;"
    )
    .unwrap();
    for f in &s.fields {
        let write = write_stmt(&f.kind, &format!("(&self.{})", ident(&f.name)));
        if f.revision > 0 {
            writeln!(
                out,
                "            if self.revision >= {} {{ {write} }}",
                f.revision
            )
            .unwrap();
        } else {
            writeln!(out, "            {write}").unwrap();
        }
    }
    writeln!(out, "        }});\n    }}\n}}").unwrap();
}

fn tuple(fields: &[Field]) -> String {
    match fields {
        [] => "()".into(),
        [one] => rust_type(&one.kind),
        many => format!(
            "({})",
            many.iter()
                .map(|f| rust_type(&f.kind))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn read_all(fields: &[Field]) -> String {
    match fields {
        [] => "()".into(),
        [one] => read_expr(&one.kind),
        many => format!(
            "({})",
            many.iter()
                .map(|f| read_expr(&f.kind))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn write_all(fields: &[Field], value: &str) -> String {
    match fields {
        [] => String::new(),
        [one] => write_stmt(&one.kind, &format!("(&{value})")),
        many => many
            .iter()
            .enumerate()
            .map(|(i, f)| write_stmt(&f.kind, &format!("(&{value}.{i})")))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn protocol(out: &mut String, p: &Protocol, id: u16) {
    let module = snake(&p.name);
    writeln!(
        out,
        "pub mod {module} {{\n    #![allow(unused_imports)]\n    use super::*;"
    )
    .unwrap();
    writeln!(
        out,
        "    pub const ID: u16 = {id};\n    pub const NAME: &str = {:?};",
        p.name
    )
    .unwrap();
    writeln!(out, "    pub mod method {{").unwrap();
    for m in &p.methods {
        writeln!(
            out,
            "        pub const {}: u32 = {};",
            m.name.to_ascii_uppercase(),
            m.id
        )
        .unwrap();
    }
    writeln!(out, "    }}").unwrap();
    writeln!(
        out,
        "    pub fn method_name(id: u32) -> Option<&'static str> {{\n        Some(match id {{"
    )
    .unwrap();
    for m in &p.methods {
        writeln!(out, "            {} => {:?},", m.id, m.name).unwrap();
    }
    writeln!(out, "            _ => return None,\n        }})\n    }}").unwrap();

    writeln!(out, "    pub trait Handler {{").unwrap();
    for m in &p.methods {
        let Some((request, response)) = &m.shape else {
            continue;
        };
        let args: String = request
            .iter()
            .map(|f| format!(", _{}: {}", f.name, rust_type(&f.kind)))
            .collect();
        writeln!(
            out,
            "        fn {}(&mut self{args}) -> Result<{}, u32> {{ Err(NOT_IMPLEMENTED) }}",
            ident(&m.name),
            tuple(response)
        )
        .unwrap();
    }
    writeln!(out, "    }}").unwrap();

    writeln!(out, "    pub fn dispatch(h: &mut impl Handler, method: u32, r: &mut Reader, w: &mut Writer) -> Option<Result<(), u32>> {{").unwrap();
    writeln!(
        out,
        "        let _ = (&h, &r, &w);\n        Some(match method {{"
    )
    .unwrap();
    for m in &p.methods {
        match &m.shape {
            None => writeln!(out, "            {} => Err(NOT_IMPLEMENTED),", m.id).unwrap(),
            Some((request, response)) => {
                writeln!(out, "            {} => (|| {{", m.id).unwrap();
                for f in request {
                    writeln!(
                        out,
                        "                let a_{}: {} = if r.is_empty() {{ Default::default() }} else {{ {} }};",
                        f.name,
                        rust_type(&f.kind),
                        read_expr(&f.kind)
                    )
                    .unwrap();
                }
                let args = request
                    .iter()
                    .map(|f| format!("a_{}", f.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                writeln!(
                    out,
                    "                let out = h.{}({args})?;",
                    ident(&m.name)
                )
                .unwrap();
                writeln!(
                    out,
                    "                let _ = &out;\n                {}",
                    write_all(response, "out")
                )
                .unwrap();
                writeln!(out, "                Ok(())\n            }})(),").unwrap();
            }
        }
    }
    writeln!(out, "            _ => return None,\n        }})\n    }}").unwrap();

    writeln!(out, "    pub mod request {{\n        use super::super::*;").unwrap();
    for m in &p.methods {
        let Some((request, _)) = &m.shape else {
            continue;
        };
        let args = request
            .iter()
            .map(|f| format!("{}: &{}", ident(&f.name), rust_type(&f.kind)))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "        pub fn {}({args}) -> Vec<u8> {{\n            let mut w = Writer::new();\n            let w = &mut w;", ident(&m.name)).unwrap();
        for f in request {
            writeln!(out, "            {}", write_stmt(&f.kind, &ident(&f.name))).unwrap();
        }
        writeln!(out, "            std::mem::take(&mut w.bytes)\n        }}").unwrap();
    }
    writeln!(out, "    }}").unwrap();

    writeln!(out, "    pub mod response {{\n        use super::super::*;").unwrap();
    for m in &p.methods {
        let Some((_, response)) = &m.shape else {
            continue;
        };
        writeln!(
            out,
            "        pub fn {}(bytes: &[u8]) -> Decoded<{}> {{\n            let mut r = Reader::new(bytes);\n            let r = &mut r;\n            let _ = &r;\n            Ok({})\n        }}",
            ident(&m.name),
            tuple(response),
            read_all(response)
        )
        .unwrap();
    }
    writeln!(out, "    }}\n}}").unwrap();
}

fn definitions(folder: &Path) -> std::io::Result<BTreeMap<String, Definitions>> {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "proto") {
            continue;
        }
        let mut parser = Parser {
            tokens: tokens(&std::fs::read_to_string(&path)?),
            at: 0,
        };
        let mut found = Definitions::default();
        parser.file(&mut found);
        let name = path.file_stem().and_then(|s| s.to_str());
        files.insert(name.unwrap_or_default().to_string(), found);
    }
    Ok(files)
}

impl Definitions {
    fn add(&mut self, more: Definitions) {
        self.imports.extend(more.imports);
        self.structures
            .retain(|s| more.structures.iter().all(|m| m.name != s.name));
        self.structures.extend(more.structures);
        self.enums.extend(more.enums);
        for protocol in more.protocols {
            match self.protocols.iter_mut().find(|p| p.name == protocol.name) {
                Some(held) => {
                    held.methods
                        .retain(|m| protocol.methods.iter().all(|n| n.id != m.id));
                    held.methods.extend(protocol.methods);
                    held.methods.sort_by_key(|m| m.id);
                }
                None => self.protocols.push(protocol),
            }
        }
    }
}

pub fn generate(source: &Path, target: &Path) -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-changed={}", source.display());
    println!("cargo:rerun-if-changed=build/nex");
    let mut files = definitions(source)?;
    for (name, more) in definitions(&source.join("room"))? {
        files.entry(name).or_default().add(more);
    }
    let ids: BTreeMap<String, u16> = files
        .values()
        .flat_map(|d| &d.protocols)
        .filter_map(|p| p.id.map(|id| (p.name.clone(), id)))
        .collect();
    let mut out = String::new();
    for (file, definitions) in &files {
        writeln!(
            out,
            "pub mod {file} {{\n    #![allow(unused_imports)]\n    use crate::nex::wire::*;"
        )
        .unwrap();
        for import in &definitions.imports {
            writeln!(out, "    pub use super::{import}::*;").unwrap();
        }
        for (name, values) in &definitions.enums {
            writeln!(out, "pub mod {} {{", snake(name)).unwrap();
            for (key, value) in values {
                writeln!(out, "    pub const {key}: u32 = {value};").unwrap();
            }
            writeln!(out, "}}").unwrap();
        }
        for s in &definitions.structures {
            structure(&mut out, s);
        }
        for p in &definitions.protocols {
            let id =
                p.id.or_else(|| {
                    p.parent
                        .as_ref()
                        .and_then(|parent| ids.get(parent).copied())
                })
                .ok_or_else(|| format!("protocol {} has no id", p.name))?;
            protocol(&mut out, p, id);
        }
        writeln!(out, "}}").unwrap();
    }
    std::fs::write(target.join("nex.rs"), out)?;
    let (set, wires) = descriptors::describe(&files, &ids);
    std::fs::write(target.join("nex_wires.rs"), wires)?;
    std::fs::write(target.join("nex.bin"), prost::Message::encode_to_vec(&set))?;
    Ok(())
}
