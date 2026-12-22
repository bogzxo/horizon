//! The `.hmesh` file (plan section 4.6). Slot 1C fills it.

use std::io;

use crate::{HMeshError, NaniteMesh};

pub(crate) fn write(_mesh: &NaniteMesh, _out: &mut impl io::Write) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "writing .hmesh files is not built yet"))
}

pub(crate) fn read(_bytes: &[u8]) -> Result<NaniteMesh, HMeshError> {
    Err(HMeshError::NotBuilt)
}
