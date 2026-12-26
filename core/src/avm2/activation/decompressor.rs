//! Decompressing data for scripts that would do so by themselves
//!
//! Before version 11, Flash Player couldn't decompress data without a header, which is what ZIP
//! archives consist of. So there are libraries that do this in ActionScript. They go through the
//! data bit by bit, and a single picture can take them hundreds of milliseconds.
//!
//! Such a method is recognised by what it does: it takes an empty `ByteArray`, and fills it with
//! the decompressed content of another one that its object holds. Methods that look like they could
//! do that are put to the test with a few samples. This happens with a copy of the object, and only
//! for as long as the method doesn't try to have any other effect, see `super::watch`. If it gets
//! all of them right, there's no need to run it any more.

use crate::avm2::Error;
use crate::avm2::activation::Activation;
use crate::avm2::bytearray::ByteArrayStorage;
use crate::avm2::function::{FunctionArgs, exec};
use crate::avm2::memo::{Rehearsal, Results, Shortcut, is_same};
use crate::avm2::method::Method;
use crate::avm2::object::{ByteArrayObject, ClassObject, Object, ScriptObject, TObject};
use crate::avm2::property::Property;
use crate::avm2::scope::ScopeChain;
use crate::avm2::value::Value;
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use std::cell::Cell;

/// Anything that gets larger than this is left to the script.
const MAX_LENGTH: usize = 64 << 20;

impl<'gc> Activation<'_, 'gc> {
    /// Does what the given method is about to do, if that's just to decompress some data. Returns
    /// `None` if it has to be run.
    pub(super) fn decompress(
        &mut self,
        method: Method<'gc>,
        scope: ScopeChain<'gc>,
        receiver: Value<'gc>,
        bound_superclass: Option<ClassObject<'gc>>,
    ) -> Option<Result<Value<'gc>, Error<'gc>>> {
        if !self.context.avm2.memos.settings.is_enabled {
            return None;
        }

        let Value::Object(Object::ScriptObject(object)) = receiver else {
            return None;
        };
        let argument = self.arguments(method).first().map(Cell::get);
        let output = argument.and_then(|argument| self.as_plain_byte_array(argument))?;

        let trial = method.trial();
        if trial.shortcut() == Shortcut::MaybeDecompressor {
            if self.context.avm2.memos.is_watching() {
                return None;
            }

            // It has to run while it's being tested
            trial.set_shortcut(Shortcut::None);
            let tested = (0..object.base().vtable().slot_count()).find_map(|slot| {
                let result = self.test_decompressor(method, scope, object, slot, bound_superclass);
                result.map(|result| Shortcut::Decompressor { slot, result })
            });
            trial.set_shortcut(tested.unwrap_or(Shortcut::None));
        }

        let Shortcut::Decompressor { slot, result } = trial.shortcut() else {
            return None;
        };
        let input = self.as_plain_byte_array(object.base().get_slot(slot))?;
        if output.storage().len() > 0 {
            return None;
        }

        // The script knows what to do if there's something wrong with the data.
        let content = decompress(input.storage().bytes())?;
        if self.context.avm2.memos.is_watching()
            && let Err(error) = self.end_watch("decompresses data")
        {
            return Some(Err(error));
        }

        self.context.avm2.memos.statistics.decompressions += 1;
        let is_written = output.storage_mut().write_at(&content, 0).is_ok();
        is_written.then(|| Ok(result.into()))
    }

    /// Instances of other classes could work differently.
    pub(super) fn as_plain_byte_array(&self, value: Value<'gc>) -> Option<ByteArrayObject<'gc>> {
        let class = self.context.avm2.classes().bytearray;
        match value {
            Value::Object(Object::ByteArrayObject(object)) => {
                let is_plain = object.base().instance_class() == class.inner_class_definition();
                is_plain.then_some(object)
            }
            _ => None,
        }
    }

    /// Finds out whether a method decompresses the data in the given slot. If so, returns what the
    /// method then returns.
    fn test_decompressor(
        &mut self,
        method: Method<'gc>,
        scope: ScopeChain<'gc>,
        object: ScriptObject<'gc>,
        slot: usize,
        bound_superclass: Option<ClassObject<'gc>>,
    ) -> Option<i32> {
        self.as_plain_byte_array(object.base().get_slot(slot))?;
        if !object.base().is_sealed() {
            return None;
        }

        // All samples use the same one, to see that it doesn't matter what the last one has left.
        let copy = object.copy(self.gc());
        let mut result = None;
        for (data, content) in samples() {
            let context = &mut *self.context;
            let input = ByteArrayStorage::from_vec(context, data.clone());
            let input = ByteArrayObject::from_storage(context, input);
            let output = ByteArrayStorage::new(context);
            let output = ByteArrayObject::from_storage(context, output);
            copy.base().set_slot(slot, input.into(), self.gc());

            let results = Results::for_nothing(self.gc());
            self.start_watch(results, Some(Rehearsal::Random));
            self.note_creation(copy.into());
            self.note_creation(input.into());
            self.note_creation(output.into());
            let args = &[output.into()];
            let args = FunctionArgs::from_slice(args);
            let value = exec(
                method,
                scope,
                copy.into(),
                bound_superclass,
                args,
                self,
                None,
            );
            self.context.avm2.memos.watcher = None;

            let Ok(Value::Integer(value)) = value else {
                return None;
            };
            let (input, output) = (input.storage(), output.storage());
            let is_right = output.bytes() == content
                && output.position() == 0
                && input.bytes() == data
                && input.position() == 0
                && result.is_none_or(|result| result == value);
            if !is_right {
                return None;
            }
            result = Some(value);
        }

        // What the method leaves behind won't be there any more, so nothing else may know about it.
        let is_private = |changed_slot| {
            object
                .base()
                .vtable()
                .resolved_traits()
                .filter(|(_, _, property)| {
                    matches!(
                        property,
                        Property::Slot { slot_id } | Property::ConstSlot { slot_id }
                            if *slot_id == changed_slot
                    )
                })
                .all(|(_, namespace, _)| namespace.is_private())
        };
        (0..object.base().vtable().slot_count())
            .filter(|id| {
                *id != slot && !is_same(object.base().get_slot(*id), copy.base().get_slot(*id))
            })
            .all(is_private)
            .then_some(result)
            .flatten()
    }
}

/// Returns the content of compressed data without a header, unless something is wrong with it. Like
/// the scripts, this ignores anything that comes after that.
fn decompress(data: &[u8]) -> Option<Vec<u8>> {
    let mut decompress = Decompress::new(false);
    let mut content = Vec::with_capacity(4 * data.len());
    loop {
        if content.len() == content.capacity() {
            content.reserve(content.len().max(1024));
        }

        let progress = (decompress.total_in(), decompress.total_out());
        let rest = &data[decompress.total_in() as usize..];
        match decompress.decompress_vec(rest, &mut content, FlushDecompress::None) {
            Ok(Status::StreamEnd) => return Some(content),
            // It doesn't always get to the end at once, even if there's enough room
            Ok(_) if progress != (decompress.total_in(), decompress.total_out()) => {}
            _ => return None,
        }
        if content.len() > MAX_LENGTH {
            return None;
        }
    }
}

/// Compressed data with every kind of block that there is, each along with its content.
fn samples() -> Vec<(Vec<u8>, Vec<u8>)> {
    // Blocks of less than 48 bytes don't get codes of their own.
    let short_text = b"\xFE\xFF Some text, some text, some more text";

    // This has some repetitions right next to each other, and others that are farther away.
    let long_text: Vec<u8> = (0..90u32)
        .flat_map(|i| [b'a' + (i % 7) as u8, b'-', b'0' + (i * i % 11) as u8])
        .chain(short_text.iter().copied())
        .chain([b'!'; 20])
        .collect();

    [
        (Compression::none(), vec![&short_text[..]]),
        (Compression::best(), vec![&short_text[..]]),
        (Compression::best(), vec![&long_text[..]]),
        (Compression::best(), vec![&long_text[..], short_text]),
    ]
    .into_iter()
    .map(|(level, parts)| (compress(level, &parts), parts.concat()))
    .collect()
}

/// Compresses data, with the parts in separate blocks.
fn compress(level: Compression, parts: &[&[u8]]) -> Vec<u8> {
    let mut compress = Compress::new(level, false);
    let mut data = Vec::with_capacity(1024);
    for (i, part) in parts.iter().enumerate() {
        let flush = if i + 1 == parts.len() {
            FlushCompress::Finish
        } else {
            FlushCompress::Sync
        };
        compress
            .compress_vec(part, &mut data, flush)
            .expect("There is enough room");
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_have_all_kinds_of_blocks() {
        let samples = samples();
        // This is what the bits after the first one stand for.
        let kinds: Vec<u8> = samples.iter().map(|(data, _)| data[0] >> 1 & 3).collect();
        assert_eq!(kinds, [0, 1, 2, 2]);
        for (data, content) in samples {
            assert_eq!(decompress(&data), Some(content));
        }
    }

    #[test]
    fn decompresses_only_complete_data() {
        let content: Vec<u8> = (0..60_000u32).map(|i| (i * i >> 7) as u8).collect();
        let mut data = compress_all(&content);
        assert_eq!(decompress(&data[..data.len() - 1]), None);
        data.extend(b"more");
        assert_eq!(decompress(&data), Some(content));
        assert_eq!(decompress(b""), None);
        assert_eq!(decompress(b"\xFF"), None);
    }

    fn compress_all(content: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(content).unwrap();
        encoder.finish().unwrap()
    }
}
