use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use protox::prost_reflect::prost_types::{
    DescriptorProto, FieldDescriptorProto, FileDescriptorProto, FileDescriptorSet,
    MethodDescriptorProto, ServiceDescriptorProto, field_descriptor_proto,
};

use super::{Definitions, Field, Type};

type Kind = field_descriptor_proto::Type;

const COMMON: &str = "common";
const BASE: i32 = 1001;
const REVISION: i32 = 1002;

struct Names<'a> {
    files: &'a BTreeMap<String, Definitions>,
}

impl Names<'_> {
    fn home(&self, file: &str, name: &str) -> Option<String> {
        let definitions = self.files.get(file)?;
        if definitions.structures.iter().any(|s| s.name == name) {
            return Some(file.to_string());
        }
        definitions.imports.iter().find_map(|i| self.home(i, name))
    }

    fn message(&self, file: &str, name: &str) -> String {
        let home = match name {
            "Data" | "ResultRange" | "AnyData" => COMMON.to_string(),
            "NotificationEvent" => "notification".to_string(),
            _ => self
                .home(file, name)
                .unwrap_or_else(|| panic!("{file}: unknown structure {name}")),
        };
        format!("nex.{home}.{name}")
    }
}

struct File<'a> {
    names: &'a Names<'a>,
    file: &'a str,
    messages: BTreeMap<String, DescriptorProto>,
    wire: String,
    needs: BTreeSet<String>,
}

fn joined(kind: &Type) -> String {
    let mut out = kind.name.clone();
    for arg in &kind.args {
        write!(out, "_{}", joined(arg)).unwrap();
    }
    out
}

fn field(
    name: &str,
    number: i32,
    kind: Kind,
    message: Option<String>,
    many: bool,
) -> FieldDescriptorProto {
    use field_descriptor_proto::Label;
    FieldDescriptorProto {
        name: Some(name.to_string()),
        number: Some(number),
        r#type: Some(kind as i32),
        type_name: message.map(|m| format!(".{m}")),
        label: Some(if many {
            Label::Repeated
        } else {
            Label::Optional
        } as i32),
        json_name: Some(name.to_string()),
        ..Default::default()
    }
}

impl File<'_> {
    fn add(&mut self, name: &str, fields: Vec<FieldDescriptorProto>) -> String {
        let message = DescriptorProto {
            name: Some(name.to_string()),
            field: fields,
            ..Default::default()
        };
        self.messages.insert(name.to_string(), message);
        format!("nex.{}.{name}", self.file)
    }

    fn plain(&mut self, kind: &Type) -> (Kind, Option<String>) {
        match kind.name.as_str() {
            "uint8" | "uint16" | "uint32" | "result" => (Kind::Uint32, None),
            "uint64" | "pid" | "datetime" => (Kind::Uint64, None),
            "sint8" | "sint16" | "sint32" => (Kind::Int32, None),
            "sint64" => (Kind::Int64, None),
            "float" => (Kind::Float, None),
            "double" => (Kind::Double, None),
            "bool" => (Kind::Bool, None),
            "string" | "stationurl" => (Kind::String, None),
            "buffer" | "qbuffer" | "variant" => (Kind::Bytes, None),
            "list" | "map" => {
                let name = format!("Held_{}", joined(kind));
                let items = self.typed("items", 1, kind);
                let message = self.add(&name, vec![items]);
                (Kind::Message, Some(message))
            }
            other => {
                let other = if other == "anydata" { "AnyData" } else { other };
                let message = self.names.message(self.file, other);
                self.need(&message);
                (Kind::Message, Some(message))
            }
        }
    }

    fn need(&mut self, message: &str) {
        let home = message.split('.').nth(1).unwrap_or_default();
        if home != self.file {
            self.needs.insert(format!("{home}.proto"));
        }
    }

    fn typed(&mut self, name: &str, number: i32, kind: &Type) -> FieldDescriptorProto {
        match kind.name.as_str() {
            "list" => {
                let (inner, message) = self.plain(&kind.args[0]);
                field(name, number, inner, message, true)
            }
            "map" => {
                let fields = vec![
                    self.typed("key", 1, &kind.args[0]),
                    self.typed("value", 2, &kind.args[1]),
                ];
                let entry = self.add(&format!("Entry_{}", joined(kind)), fields);
                field(name, number, Kind::Message, Some(entry), true)
            }
            _ => {
                let (inner, message) = self.plain(kind);
                field(name, number, inner, message, false)
            }
        }
    }

    fn wire(&self, kind: &Type) -> String {
        let inner = |at: usize| self.wire(&kind.args[at]);
        match kind.name.as_str() {
            "uint8" => "Wire::U8".into(),
            "uint16" => "Wire::U16".into(),
            "uint32" | "result" => "Wire::U32".into(),
            "uint64" | "datetime" => "Wire::U64".into(),
            "pid" => "Wire::Pid".into(),
            "sint8" => "Wire::I8".into(),
            "sint16" => "Wire::I16".into(),
            "sint32" => "Wire::I32".into(),
            "sint64" => "Wire::I64".into(),
            "float" => "Wire::F32".into(),
            "double" => "Wire::F64".into(),
            "bool" => "Wire::Bool".into(),
            "string" | "stationurl" => "Wire::Text".into(),
            "buffer" => "Wire::Buffer".into(),
            "qbuffer" => "Wire::QBuffer".into(),
            "anydata" => "Wire::AnyData".into(),
            "variant" => "Wire::Variant".into(),
            "list" => format!("Wire::List(&{})", inner(0)),
            "map" => format!("Wire::Map(&{}, &{})", inner(0), inner(1)),
            _ => "Wire::Structure".into(),
        }
    }

    fn message(&mut self, name: &str, parent: Option<&str>, structure: bool, fields: &[Field]) {
        let mut out = Vec::new();
        for (i, f) in fields.iter().enumerate() {
            assert!(
                !["base", "revision"].contains(&f.name.as_str()) || !structure,
                "{name}.{}",
                f.name
            );
            out.push(self.typed(&f.name, i as i32 + 1, &f.kind));
        }
        if let Some(parent) = parent {
            let message = self.names.message(self.file, parent);
            self.need(&message);
            out.push(field("base", BASE, Kind::Message, Some(message), false));
        }
        if structure {
            out.push(field("revision", REVISION, Kind::Uint32, None, false));
        }
        let full = self.add(name, out);
        let wires: Vec<String> = fields
            .iter()
            .map(|f| format!("({:?}, {}, {})", f.name, self.wire(&f.kind), f.revision))
            .collect();
        writeln!(self.wire, "    ({full:?}, &[{}]),", wires.join(", ")).unwrap();
    }

    fn finish(self, services: Vec<ServiceDescriptorProto>) -> (FileDescriptorProto, String) {
        let file = FileDescriptorProto {
            name: Some(format!("{}.proto", self.file)),
            package: Some(format!("nex.{}", self.file)),
            dependency: self.needs.into_iter().collect(),
            message_type: self.messages.into_values().collect(),
            service: services,
            syntax: Some("proto3".into()),
            ..Default::default()
        };
        (file, self.wire)
    }
}

fn number(name: &str) -> Field {
    Field {
        kind: Type {
            name: name.into(),
            args: Vec::new(),
        },
        name: String::new(),
        default: None,
        revision: 0,
    }
}

fn named(name: &str, mut field: Field) -> Field {
    field.name = name.into();
    field
}

pub fn describe(
    files: &BTreeMap<String, Definitions>,
    ids: &BTreeMap<String, u16>,
) -> (FileDescriptorSet, String) {
    let names = Names { files };
    let start = |file| File {
        names: &names,
        file,
        messages: BTreeMap::new(),
        wire: String::new(),
        needs: BTreeSet::new(),
    };
    let mut set = FileDescriptorSet::default();
    let mut wires = String::new();
    let mut protocols = String::new();
    let mut common = start(COMMON);
    common.message("Data", None, true, &[]);
    let range = [
        named("offset", number("uint32")),
        named("size", number("uint32")),
    ];
    common.message("ResultRange", None, true, &range);
    let any = [
        named("name", number("string")),
        named("body", number("buffer")),
    ];
    common.message("AnyData", None, false, &any);
    let (file, wire) = common.finish(Vec::new());
    set.file.push(file);
    wires.push_str(&wire);
    for (name, definitions) in files {
        let mut file = start(name);
        for s in &definitions.structures {
            file.message(&s.name, s.parent.as_deref(), true, &s.fields);
        }
        let mut services = Vec::new();
        for p in &definitions.protocols {
            let mut methods = Vec::new();
            for m in &p.methods {
                let Some((request, response)) = &m.shape else {
                    continue;
                };
                let (asked, told) = (
                    format!("{}_{}_request", p.name, m.name),
                    format!("{}_{}_response", p.name, m.name),
                );
                file.message(&asked, None, false, request);
                file.message(&told, None, false, response);
                methods.push(MethodDescriptorProto {
                    name: Some(m.name.clone()),
                    input_type: Some(format!(".nex.{name}.{asked}")),
                    output_type: Some(format!(".nex.{name}.{told}")),
                    ..Default::default()
                });
            }
            services.push(ServiceDescriptorProto {
                name: Some(p.name.clone()),
                method: methods,
                ..Default::default()
            });
            let id = p.id.or_else(|| ids.get(p.parent.as_ref()?).copied());
            let known: Vec<String> = p
                .methods
                .iter()
                .map(|m| format!("({}, {:?})", m.id, m.name))
                .collect();
            writeln!(
                protocols,
                "    Protocol {{ file: {name:?}, name: {:?}, id: {}, methods: &[{}] }},",
                p.name,
                id.unwrap_or_default(),
                known.join(", ")
            )
            .unwrap();
        }
        let (file, wire) = file.finish(services);
        set.file.push(file);
        wires.push_str(&wire);
    }
    let mut out = String::new();
    writeln!(
        out,
        "pub static STRUCTURES: &[(&str, Fields)] = &[\n{wires}];"
    )
    .unwrap();
    writeln!(out, "pub static PROTOCOLS: &[Protocol] = &[\n{protocols}];").unwrap();
    (set, out)
}
