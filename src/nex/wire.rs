pub use super::proto::notification::NotificationEvent;
pub use super::result::NOT_IMPLEMENTED;
pub use super::stream::{DecodeError, Decoded, Reader, Writer};

pub trait Structure: Sized {
    const NAME: &'static str;
    fn read(r: &mut Reader) -> Decoded<Self>;
    fn write(&self, w: &mut Writer);

    fn bytes(&self) -> Vec<u8> {
        let mut w = Writer::new();
        self.write(&mut w);
        w.into_bytes()
    }

    fn parse(bytes: &[u8]) -> Decoded<Self> {
        Self::read(&mut Reader::new(bytes))
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Data {
    pub revision: u8,
}

impl Structure for Data {
    const NAME: &'static str = "Data";
    fn read(r: &mut Reader) -> Decoded<Self> {
        r.structure(|_, revision| Ok(Self { revision }))
    }
    fn write(&self, w: &mut Writer) {
        w.structure(self.revision, |_| {});
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultRange {
    pub revision: u8,
    pub offset: u32,
    pub size: u32,
}

impl Default for ResultRange {
    fn default() -> Self {
        Self {
            revision: 0,
            offset: 0,
            size: 10,
        }
    }
}

impl Structure for ResultRange {
    const NAME: &'static str = "ResultRange";
    fn read(r: &mut Reader) -> Decoded<Self> {
        r.structure(|r, revision| {
            Ok(Self {
                revision,
                offset: r.u32()?,
                size: r.u32()?,
            })
        })
    }
    fn write(&self, w: &mut Writer) {
        w.structure(self.revision, |w| {
            w.u32(self.offset).u32(self.size);
        });
    }
}

impl ResultRange {
    pub fn apply<T>(&self, items: Vec<T>) -> Vec<T> {
        let offset = if self.offset == u32::MAX {
            0
        } else {
            self.offset as usize
        };
        let size = if self.size == 0 {
            usize::MAX
        } else {
            self.size as usize
        };
        items.into_iter().skip(offset).take(size).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AnyData {
    pub name: String,
    pub body: Vec<u8>,
}

impl AnyData {
    pub fn of<T: Structure>(value: &T) -> Self {
        Self {
            name: T::NAME.to_string(),
            body: value.bytes(),
        }
    }

    pub fn get<T: Structure>(&self) -> Option<T> {
        (self.name == T::NAME)
            .then(|| T::parse(&self.body).ok())
            .flatten()
    }

    pub fn read(r: &mut Reader) -> Decoded<Self> {
        let (name, body) = r.any_data()?;
        Ok(Self {
            name,
            body: body.to_vec(),
        })
    }

    pub fn write(&self, w: &mut Writer) {
        w.string(&self.name)
            .u32(self.body.len() as u32 + 4)
            .buffer(&self.body);
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Variant {
    #[default]
    None,
    Signed(i64),
    Double(f64),
    Flag(bool),
    Text(String),
    DateTime(u64),
    Unsigned(u64),
}

impl Variant {
    pub fn read(r: &mut Reader) -> Decoded<Self> {
        Ok(match r.u8()? {
            0 => Self::None,
            1 => Self::Signed(r.i64()?),
            2 => Self::Double(r.f64()?),
            3 => Self::Flag(r.bool()?),
            4 => Self::Text(r.string()?),
            5 => Self::DateTime(r.u64()?),
            6 => Self::Unsigned(r.u64()?),
            _ => return Err(DecodeError("unknown variant type")),
        })
    }

    pub fn write(&self, w: &mut Writer) {
        match self {
            Self::None => w.u8(0),
            Self::Signed(v) => w.u8(1).i64(*v),
            Self::Double(v) => w.u8(2).f64(*v),
            Self::Flag(v) => w.u8(3).bool(*v),
            Self::Text(v) => w.u8(4).string(v),
            Self::DateTime(v) => w.u8(5).u64(*v),
            Self::Unsigned(v) => w.u8(6).u64(*v),
        };
    }
}
