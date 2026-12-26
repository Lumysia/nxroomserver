use std::collections::HashMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError(pub &'static str);

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DecodeError {}

pub type Decoded<T> = Result<T, DecodeError>;

#[derive(Default)]
pub struct Writer {
    pub bytes: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.bytes.push(v);
        self
    }
    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.u8(v as u8)
    }
    pub fn u16(&mut self, v: u16) -> &mut Self {
        self.raw(&v.to_le_bytes())
    }
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.raw(&v.to_le_bytes())
    }
    pub fn u64(&mut self, v: u64) -> &mut Self {
        self.raw(&v.to_le_bytes())
    }
    pub fn i32(&mut self, v: i32) -> &mut Self {
        self.raw(&v.to_le_bytes())
    }
    pub fn i64(&mut self, v: i64) -> &mut Self {
        self.raw(&v.to_le_bytes())
    }
    pub fn f64(&mut self, v: f64) -> &mut Self {
        self.raw(&v.to_le_bytes())
    }
    pub fn raw(&mut self, v: &[u8]) -> &mut Self {
        self.bytes.extend_from_slice(v);
        self
    }
    pub fn pid(&mut self, v: u64) -> &mut Self {
        self.u64(v)
    }
    pub fn result(&mut self, code: u32) -> &mut Self {
        self.u32(code)
    }
    pub fn string(&mut self, v: &str) -> &mut Self {
        self.u16(v.len() as u16 + 1).raw(v.as_bytes()).u8(0)
    }
    pub fn buffer(&mut self, v: &[u8]) -> &mut Self {
        self.u32(v.len() as u32).raw(v)
    }
    pub fn qbuffer(&mut self, v: &[u8]) -> &mut Self {
        self.u16(v.len() as u16).raw(v)
    }
    pub fn list<T>(&mut self, items: &[T], mut each: impl FnMut(&mut Self, &T)) -> &mut Self {
        self.u32(items.len() as u32);
        for item in items {
            each(self, item);
        }
        self
    }
    pub fn structure(&mut self, version: u8, body: impl FnOnce(&mut Writer)) -> &mut Self {
        let mut inner = Writer::new();
        body(&mut inner);
        self.u8(version).buffer(&inner.bytes)
    }
    pub fn any_data(&mut self, name: &str, body: impl FnOnce(&mut Writer)) -> &mut Self {
        let mut inner = Writer::new();
        body(&mut inner);
        self.string(name)
            .u32(inner.bytes.len() as u32 + 4)
            .buffer(&inner.bytes)
    }
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

pub type Names = HashMap<u64, u64>;

pub struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    names: Option<&'a Names>,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            names: None,
        }
    }

    /// Reads every player id through `names`: the account ids in it become the ids they stand for.
    pub fn naming(bytes: &'a [u8], names: &'a Names) -> Self {
        Self {
            names: Some(names),
            ..Self::new(bytes)
        }
    }

    pub fn take(&mut self, n: usize) -> Decoded<&'a [u8]> {
        let end = self
            .at
            .checked_add(n)
            .filter(|&e| e <= self.bytes.len())
            .ok_or(DecodeError("short read"))?;
        let out = &self.bytes[self.at..end];
        self.at = end;
        Ok(out)
    }
    fn array<const N: usize>(&mut self) -> Decoded<[u8; N]> {
        Ok(self.take(N)?.try_into().unwrap())
    }
    pub fn u8(&mut self) -> Decoded<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn bool(&mut self) -> Decoded<bool> {
        Ok(self.u8()? != 0)
    }
    pub fn u16(&mut self) -> Decoded<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    pub fn u32(&mut self) -> Decoded<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    pub fn u64(&mut self) -> Decoded<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }
    pub fn i32(&mut self) -> Decoded<i32> {
        Ok(i32::from_le_bytes(self.array()?))
    }
    pub fn i64(&mut self) -> Decoded<i64> {
        Ok(i64::from_le_bytes(self.array()?))
    }
    pub fn f64(&mut self) -> Decoded<f64> {
        Ok(f64::from_le_bytes(self.array()?))
    }
    pub fn pid(&mut self) -> Decoded<u64> {
        let id = self.u64()?;
        let named = self.names.and_then(|names| names.get(&id));
        Ok(named.copied().unwrap_or(id))
    }
    pub fn string(&mut self) -> Decoded<String> {
        let n = self.u16()? as usize;
        let raw = self.take(n)?;
        let text = raw.strip_suffix(&[0]).unwrap_or(raw);
        Ok(String::from_utf8_lossy(text).into_owned())
    }
    pub fn buffer(&mut self) -> Decoded<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    pub fn qbuffer(&mut self) -> Decoded<&'a [u8]> {
        let n = self.u16()? as usize;
        self.take(n)
    }
    pub fn list<T>(&mut self, mut each: impl FnMut(&mut Self) -> Decoded<T>) -> Decoded<Vec<T>> {
        let n = self.u32()? as usize;
        let mut out = Vec::with_capacity(n.min(1024));
        for _ in 0..n {
            out.push(each(self)?);
        }
        Ok(out)
    }
    pub fn structure<T>(
        &mut self,
        body: impl FnOnce(&mut Reader<'a>, u8) -> Decoded<T>,
    ) -> Decoded<T> {
        let version = self.u8()?;
        let mut inner = Reader {
            bytes: self.buffer()?,
            at: 0,
            names: self.names,
        };
        body(&mut inner, version)
    }
    pub fn structure_raw(&mut self) -> Decoded<(u8, &'a [u8])> {
        let version = self.u8()?;
        Ok((version, self.buffer()?))
    }
    pub fn any_data(&mut self) -> Decoded<(String, &'a [u8])> {
        let name = self.string()?;
        self.u32()?;
        Ok((name, self.buffer()?))
    }
    pub fn rest(&mut self) -> &'a [u8] {
        let out = &self.bytes[self.at..];
        self.at = self.bytes.len();
        out
    }
    pub fn is_empty(&self) -> bool {
        self.at >= self.bytes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut w = Writer::new();
        w.string("abc").buffer(&[1, 2]).list(&[5u32, 6], |w, v| {
            w.u32(*v);
        });
        w.structure(1, |w| {
            w.u64(9);
        });
        let bytes = w.into_bytes();
        let mut r = Reader::new(&bytes);
        assert_eq!(r.string().unwrap(), "abc");
        assert_eq!(r.buffer().unwrap(), &[1, 2]);
        assert_eq!(r.list(|r| r.u32()).unwrap(), vec![5, 6]);
        assert_eq!(r.structure(|r, v| Ok((v, r.u64()?))).unwrap(), (1, 9));
        assert!(r.is_empty());
    }
}
