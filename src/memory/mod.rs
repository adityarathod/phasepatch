use std::marker::PhantomData;
use core::fmt;

use crate::log::ScopedLogger;

#[cfg(target_os = "windows")]
pub mod windows_memory;
#[cfg(target_os = "windows")]
pub type ActiveBackend = windows_memory::WindowsMem;

#[cfg(target_os = "macos")]
pub mod macos_memory;
#[cfg(target_os = "macos")]
pub type ActiveBackend = macos_memory::MacMemory;

pub trait MemBackend{
    // fn new() -> Result<Box<dyn MemBackend>, String>;
    fn get_base_offset(&self) -> usize;
    fn read<T>(&self, address: usize) -> Result<T, MemoryReadError>;
}

pub struct MemReader{
    backend: ActiveBackend,
    base: usize,
}

impl MemReader{
    pub fn new() -> Result<Self, MemoryReadError>{
        let backend = ActiveBackend::new()?;
        Ok(MemReader { base: backend.get_base_offset(), backend })
    }

    pub fn new_value<T>(&self, offsets: &Pointer) -> Result<Value<T>, MemoryReadError>{
        Value::new(self, offsets)
    } 

    pub fn new_pointerchain_value<T>(&self, offsets: Pointer) -> PointerChainValue<T>{
        PointerChainValue::new(self, offsets)
    }
    pub fn new_pointerchain_values<T>(
        &self,
        pointers: &[Pointer],
    ) -> Vec<PointerChainValue<T>> {
        pointers
            .iter()
            .map(|x| self.new_pointerchain_value(x.clone()))
            .collect()
    }

    pub fn read<T>(&self, address: usize) -> Result<T, MemoryReadError>{
        self.backend.read::<T>(address)
    }

    /// Resolve the chain without dereferencing its final offset. This is also
    /// needed when a chain describes an object's address rather than a value.
    pub fn resolve_address(&self, pointer: &Pointer) -> Result<usize, MemoryReadError> {
        pointer.resolve_with(self.base, |address| self.read::<usize>(address))
    }

}


pub struct Value<T> {
    address: usize,
    _marker: PhantomData<T>,
}

impl<T> Value<T> {
    fn new(mem: &MemReader, pointer: &Pointer) -> Result<Value<T>, MemoryReadError> {
        let address = mem.resolve_address(pointer)?;

        Ok(Value::<T> {
            address,
            _marker: PhantomData::<T>,
        })
    }

    pub fn read(&self, mem: &MemReader) -> Result<T, MemoryReadError> {
        mem.read::<T>(self.address)
    }
}




pub struct PointerChainValue<T> {
    pointer: Pointer,
    _marker: PhantomData<T>,
}

impl<T> PointerChainValue<T> {
    fn new(_mem: &MemReader, pointer: Pointer) -> PointerChainValue<T> {
        Self {
            pointer,
            _marker: PhantomData::<T>,
        }
    }



    pub fn read(&self, mem: &MemReader) -> Result<T, MemoryReadError> {
        Value::<T>::new(mem, &self.pointer)?.read(mem)
    }
}

#[derive(Debug, PartialEq, Clone)]
#[allow(dead_code)]
pub enum MemoryReadErrorType{
    ProcessNotFound,
    NullPointer,
    SnapshotFailed,
    ReadMemoryFailed,
    WriteMemoryFailed,
    ModuleNotFound,
}

#[derive(Debug, PartialEq, Clone)]
pub struct MemoryReadError {
    pub pointer: Option<Pointer>,
    pub address: usize,
    pub detail: Option<String>,
    pub error_type: MemoryReadErrorType,
}

/// A null link is an absent object (e.g. an unloaded deck), not a failed OS read.
pub fn optional_pointer_read<T>(result: Result<T, MemoryReadError>) -> Result<Option<T>, MemoryReadError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.error_type == MemoryReadErrorType::NullPointer => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(PartialEq, Clone, Debug)]
pub struct Pointer {
    pub offsets: Vec<usize>,
    pub final_offset: usize,
}

impl Pointer {
    fn resolve_with(
        &self,
        base: usize,
        mut read: impl FnMut(usize) -> Result<usize, MemoryReadError>,
    ) -> Result<usize, MemoryReadError> {
        let mut address = base;
        for offset in &self.offsets {
            address = read(address + offset).map_err(|mut error| {
                error.pointer = Some(self.clone());
                error
            })?;
            if address == 0 {
                return Err(MemoryReadError {
                    pointer: Some(self.clone()),
                    address: 0,
                    detail: Some("pointer chain contains an unloaded object".into()),
                    error_type: MemoryReadErrorType::NullPointer,
                });
            }
        }
        Ok(address + self.final_offset)
    }

    pub fn new(offests: Vec<usize>, final_offset: usize) -> Pointer {
        Pointer {
            offsets: offests,
            final_offset,
        }
    }

    pub fn from_string(input: &str, logger: &ScopedLogger) -> Result<Self, String> {
        logger.debug(&format!("Parsing pointer: {input}"));
        let split = input
            .split(' ')
            .map(hexparse)
            .collect::<Result<Vec<usize>, String>>()?;
        let last = *split.last().ok_or("Last offset is missing")?;
        Ok(Self::new(split[0..split.len() - 1].to_vec(), last))
    }
}

impl fmt::Display for Pointer {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut res = "[".to_string();
        for offset in &self.offsets {
            res += &format!("{offset:X}, ");
        }
        res += &format!("{:X}]", self.final_offset);

        write!(f, "{res}")
    }
}

fn hexparse(input: &str) -> Result<usize, String> {
    usize::from_str_radix(input, 16).map_err(|_| format!("Failed to parse hex value: {input}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_deck_link_stops_before_reading_a_low_address() {
        let pointer = Pointer::new(vec![0x10, 8, 0x2D8], 0xC0);
        let mut reads = Vec::new();
        let result = pointer.resolve_with(0x1000, |address| {
            reads.push(address);
            Ok(0)
        });
        assert_eq!(reads, [0x1010]);
        assert_eq!(optional_pointer_read(result).unwrap(), None);
    }

    #[test]
    fn absent_objects_and_failed_memory_reads_are_distinct() {
        let pointer = Pointer::new(vec![0x10], 0);
        let result = pointer.resolve_with(0x1000, |address| Err(MemoryReadError {
            pointer: None, address, detail: Some("access denied".into()),
            error_type: MemoryReadErrorType::ReadMemoryFailed,
        }));
        let error = optional_pointer_read(result).unwrap_err();
        assert_eq!(error.error_type, MemoryReadErrorType::ReadMemoryFailed);
        assert_eq!(error.pointer, Some(pointer));
    }

    #[test]
    fn object_chain_is_resolved_fresh_and_does_not_read_the_final_field() {
        let pointer = Pointer::new(vec![0x10, 8, 0x2D8], 0xC0);
        for object in [0x4000, 0x5000] {
            let mut addresses = Vec::new();
            let result = pointer.resolve_with(0x1000, |address| {
                addresses.push(address);
                Ok(match address {
                    0x1010 => 0x2000,
                    0x2008 => 0x3000,
                    0x32D8 => object,
                    _ => panic!("unexpected memory read"),
                })
            });
            assert!(matches!(result, Ok(value) if value == object + 0xC0));
            assert_eq!(addresses, [0x1010, 0x2008, 0x32D8]);
        }
    }
}


