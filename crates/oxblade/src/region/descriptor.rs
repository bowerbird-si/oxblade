use std::{str, sync::Arc};

use super::RegionSelection;

const HEADER: &[u8] = b"OXRS\x01";
const PLAIN_TEXT: u8 = 1;
const ROOT_LOOKUP: u8 = 2;
const MAX_RECORD_BYTES: usize = 16 * 1024;
const FIXED_RECORD_BYTES: usize = HEADER.len() + 1 + 8 + 96 + 8 + 8 + 16 + 32;

/// The persistent, trusted identity of a bound region selection.
///
/// Treat this value as a capability. Keep it in server-side state associated
/// with the authenticated mount, or authenticate it as part of a signed
/// snapshot before decoding it. The encoding does not authenticate the mount.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SelectionDescriptor {
    pub(crate) view: Arc<str>,
    pub(crate) source_revision: [u8; 32],
    pub(crate) revision: [u8; 32],
    pub(crate) config: [u8; 32],
    pub(crate) kind: Arc<str>,
    pub(crate) entry: usize,
    pub(crate) opener: (u32, u32),
    pub(crate) closer: (u32, u32),
    pub(crate) plain_text: bool,
    pub(crate) root_lookup: bool,
}

impl RegionSelection {
    /// Captures a trusted descriptor, only for an origin-bound selection.
    ///
    /// The descriptor omits the live engine and finder identity. It must be
    /// validated against current configuration and source before it can be used.
    /// A descriptor that would exceed the 16 KiB record limit is not issued.
    pub fn descriptor(&self) -> Option<SelectionDescriptor> {
        let bound = self.bound.as_ref()?;
        if self.view.0.len().saturating_add(self.kind.len()) > MAX_RECORD_BYTES - FIXED_RECORD_BYTES
        {
            return None;
        }
        Some(SelectionDescriptor {
            view: Arc::clone(&self.view.0),
            source_revision: self.source_revision,
            revision: self.revision,
            config: self.config.selection_identity(),
            kind: Arc::clone(&self.kind),
            entry: self.entry,
            opener: self.opener,
            closer: self.closer,
            plain_text: bound.plain_text,
            root_lookup: bound.root_lookup,
        })
    }
}

impl SelectionDescriptor {
    /// Encodes this descriptor in the stable version-1 format.
    ///
    /// In order: ASCII `OXRS`, version byte `1`, flags (bit 0 plain text,
    /// bit 1 root lookup), loader key (u64 byte length then UTF-8), raw and
    /// prepared source revisions and compile-configuration identity (32 bytes
    /// each), region kind (u64 byte length then UTF-8), zero-based entry (u64),
    /// and opener and closer byte ranges (four u32 offsets, start then end).
    /// Integers are unsigned little-endian. A 32-byte BLAKE3 checksum of all
    /// preceding bytes ends the record. It detects corruption, not forgery.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = HEADER.to_vec();
        bytes.push(
            (u8::from(self.plain_text) * PLAIN_TEXT) | (u8::from(self.root_lookup) * ROOT_LOOKUP),
        );
        write_string(&mut bytes, &self.view);
        bytes.extend(self.source_revision);
        bytes.extend(self.revision);
        bytes.extend(self.config);
        write_string(&mut bytes, &self.kind);
        bytes.extend((self.entry as u64).to_le_bytes());
        for offset in [self.opener.0, self.opener.1, self.closer.0, self.closer.1] {
            bytes.extend(offset.to_le_bytes());
        }
        let checksum = blake3::hash(&bytes);
        bytes.extend(checksum.as_bytes());
        bytes
    }

    /// Decodes bytes from trusted storage or an already authenticated snapshot.
    ///
    /// Rejects records larger than 16 KiB (16,384 bytes) before parsing, hashing,
    /// or allocating. Returns `None` for malformed, corrupted or unsupported
    /// records. Success does not establish authenticity. Never pass raw request input.
    pub fn from_trusted_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_RECORD_BYTES {
            return None;
        }
        let (body, checksum) = bytes.split_at_checked(bytes.len().checked_sub(32)?)?;
        let mut reader = Reader(body.strip_prefix(HEADER)?);
        let [flags] = reader.take()?;
        if flags & !(PLAIN_TEXT | ROOT_LOOKUP) != 0 {
            return None;
        }
        let view = reader.string()?;
        let source_revision = reader.take()?;
        let revision = reader.take()?;
        let config = reader.take()?;
        let kind = reader.string()?;
        let entry = reader.usize()?;
        let [open_start, open_end, close_start, close_end] =
            [reader.u32()?, reader.u32()?, reader.u32()?, reader.u32()?];
        if !reader.0.is_empty()
            || entry == usize::MAX
            || open_start > open_end
            || close_start > close_end
            || blake3::hash(body).as_bytes() != checksum
        {
            return None;
        }
        Some(Self {
            view: view.into(),
            source_revision,
            revision,
            config,
            kind: kind.into(),
            entry,
            opener: (open_start, open_end),
            closer: (close_start, close_end),
            plain_text: flags & PLAIN_TEXT != 0,
            root_lookup: flags & ROOT_LOOKUP != 0,
        })
    }

    /// Whether this descriptor records a plain-text selection.
    #[doc(hidden)]
    pub fn is_plain_text(&self) -> bool {
        self.plain_text
    }
}

fn write_string(bytes: &mut Vec<u8>, value: &str) {
    bytes.extend((value.len() as u64).to_le_bytes());
    bytes.extend(value.as_bytes());
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (field, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*field)
    }

    fn usize(&mut self) -> Option<usize> {
        usize::try_from(u64::from_le_bytes(self.take()?)).ok()
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take()?))
    }

    fn string(&mut self) -> Option<&'a str> {
        let length = self.usize()?;
        let (field, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        str::from_utf8(field).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_valid_records_before_decoding() {
        for (size, accepted) in [
            (MAX_RECORD_BYTES - 1, true),
            (MAX_RECORD_BYTES, true),
            (MAX_RECORD_BYTES + 1, false),
        ] {
            let descriptor = SelectionDescriptor {
                view: "x".repeat(size - FIXED_RECORD_BYTES - 1).into(),
                kind: "p".into(),
                source_revision: [0; 32],
                revision: [0; 32],
                config: [0; 32],
                entry: 0,
                opener: (0, 1),
                closer: (2, 3),
                plain_text: false,
                root_lookup: false,
            };
            let bytes = descriptor.to_bytes();
            assert_eq!(bytes.len(), size);
            assert_eq!(
                SelectionDescriptor::from_trusted_bytes(&bytes),
                accepted.then_some(descriptor)
            );
        }
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn version_one_layout_and_corruption_checks() {
        fn assert_auto_traits<T: Send + Sync + Unpin>() {}
        assert_auto_traits::<SelectionDescriptor>();
        let descriptor = SelectionDescriptor {
            view: "é".into(),
            source_revision: [0x11; 32],
            revision: [0x22; 32],
            config: [0x33; 32],
            kind: "part".into(),
            entry: 3,
            opener: (1, 2),
            closer: (10, 11),
            plain_text: true,
            root_lookup: true,
        };
        let bytes = descriptor.to_bytes();
        let mut expected = b"OXRS\x01\x03\x02\0\0\0\0\0\0\0\xc3\xa9".to_vec();
        expected.extend([0x11; 32]);
        expected.extend([0x22; 32]);
        expected.extend([0x33; 32]);
        expected.extend(
            b"\x04\0\0\0\0\0\0\0part\x03\0\0\0\0\0\0\0\x01\0\0\0\x02\0\0\0\x0a\0\0\0\x0b\0\0\0",
        );
        assert_eq!(&bytes[..bytes.len() - 32], &expected);
        assert_eq!(&bytes[expected.len()..], blake3::hash(&expected).as_bytes());
        assert_eq!(
            SelectionDescriptor::from_trusted_bytes(&bytes).unwrap(),
            descriptor
        );

        for index in 0..bytes.len() {
            assert!(SelectionDescriptor::from_trusted_bytes(&bytes[..index]).is_none());
            let mut corrupted = bytes.clone();
            corrupted[index] ^= 1;
            assert!(SelectionDescriptor::from_trusted_bytes(&corrupted).is_none());
        }
        // Bad fields are rejected even with a recomputed checksum.
        for (index, bad) in [(4, 2), (5, 0x80), (6, 0xff), (14, 0xff)] {
            let mut invalid = expected.clone();
            invalid[index] = bad;
            invalid.extend(*blake3::hash(&invalid).as_bytes());
            assert!(SelectionDescriptor::from_trusted_bytes(&invalid).is_none());
        }
        expected.push(0);
        expected.extend(*blake3::hash(&expected).as_bytes());
        assert!(SelectionDescriptor::from_trusted_bytes(&expected).is_none());
    }
}
