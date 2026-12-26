//! Decoding data for scripts that would do so by themselves
//!
//! Some games encrypt their data, and write the result as text. Flash Player has no functions to
//! undo that, so there are libraries that do it in ActionScript. They look for every single letter
//! in the alphabet, and go through all of the data several times. That adds up to seconds when a
//! game starts.
//!
//! Such methods are recognised by what they make of a few samples, like in `super::decompressor`.

use crate::avm2::Error;
use crate::avm2::activation::Activation;
use crate::avm2::bytearray::{ByteArrayStorage, Endian};
use crate::avm2::function::{FunctionArgs, exec};
use crate::avm2::memo::{Decoder, Rehearsal, Results, Shortcut};
use crate::avm2::method::Method;
use crate::avm2::object::{ByteArrayObject, ClassObject};
use crate::avm2::scope::ScopeChain;
use crate::avm2::value::Value;
use crate::string::{AvmString, WStr};
use std::cell::Cell;

/// An argument for a method that is put to the test.
enum Sample {
    Text(Vec<u8>),
    Data(Vec<u8>),
}

impl<'gc> Activation<'_, 'gc> {
    /// Returns what the given method is about to return, if all that it does is to decode some
    /// data. Returns `None` if it has to be run.
    pub(super) fn decode(
        &mut self,
        decoder: Decoder,
        method: Method<'gc>,
        scope: ScopeChain<'gc>,
        receiver: Value<'gc>,
        bound_superclass: Option<ClassObject<'gc>>,
    ) -> Option<Result<Value<'gc>, Error<'gc>>> {
        if !self.context.avm2.memos.settings.is_enabled {
            return None;
        }

        let trial = method.trial();
        if trial.shortcut() == Shortcut::MaybeDecoder(decoder) {
            if self.context.avm2.memos.is_watching() {
                return None;
            }

            // It has to run while it's being tested
            trial.set_shortcut(Shortcut::None);
            if self.test_decoder(decoder, method, scope, receiver, bound_superclass) {
                trial.set_shortcut(Shortcut::Decoder(decoder));
            }
        }
        if trial.shortcut() != Shortcut::Decoder(decoder) {
            return None;
        }

        let arguments = self.arguments(method).iter().map(Cell::get);
        let arguments = arguments.collect::<Vec<_>>();
        if self.context.avm2.memos.is_watching()
            && let Err(error) = self.end_watch("decodes data")
        {
            return Some(Err(error));
        }

        // The script knows what to do if there's something wrong with the data.
        let value = self.run_decoder(decoder, &arguments)?;
        self.context.avm2.memos.statistics.decompressions += 1;
        Some(Ok(value))
    }

    /// Does the same as the script would, with everything that this changes.
    fn run_decoder(&mut self, decoder: Decoder, arguments: &[Value<'gc>]) -> Option<Value<'gc>> {
        let output = match (decoder, arguments) {
            (Decoder::Base64, [Value::String(text)]) => {
                let content = decode_base64(text)?;
                ByteArrayStorage::from_vec(self.context, content)
            }
            (Decoder::Xxtea, [data, key]) => {
                let data = self.as_plain_byte_array(*data)?;
                let key = self.as_plain_byte_array(*key)?;
                let (content, length) = decrypt(data.storage().bytes(), key.storage().bytes())?;

                // They are read as numbers of four bytes
                for input in [data, key] {
                    let mut input = input.storage_mut();
                    let length = input.len();
                    let end = length.next_multiple_of(4);
                    input.set_length(end);
                    input.set_endian(Endian::Little);
                    input.set_position(end);
                    input.set_length(length);
                }

                let end = content.len();
                let mut output = ByteArrayStorage::from_vec(self.context, content);
                output.set_endian(Endian::Little);
                output.set_position(end);
                output.set_length(length);
                output
            }
            _ => return None,
        };
        Some(ByteArrayObject::from_storage(self.context, output).into())
    }

    /// Whether a method does exactly the same as the decoder for a few samples.
    fn test_decoder(
        &mut self,
        decoder: Decoder,
        method: Method<'gc>,
        scope: ScopeChain<'gc>,
        receiver: Value<'gc>,
        bound_superclass: Option<ClassObject<'gc>>,
    ) -> bool {
        samples(decoder).iter().all(|sample| {
            let expected_arguments = self.make_arguments(sample);
            let expected_value = self.run_decoder(decoder, &expected_arguments);
            let expected_value = expected_value.expect("There's nothing wrong with the samples");

            let arguments = self.make_arguments(sample);
            let results = Results::for_nothing(self.gc());
            self.start_watch(results, Some(Rehearsal::Random));
            for argument in &arguments {
                if let Value::Object(object) = argument {
                    self.note_creation(*object);
                }
            }
            let args = FunctionArgs::from_slice(&arguments);
            let value = exec(method, scope, receiver, bound_superclass, args, self, None);
            self.context.avm2.memos.watcher = None;

            let is_alike = |a, b| self.is_alike(a, b);
            matches!(value, Ok(value) if is_alike(value, expected_value))
                && (arguments.iter().zip(&expected_arguments)).all(|(a, b)| is_alike(*a, *b))
        })
    }

    fn make_arguments(&mut self, sample: &[Sample]) -> Vec<Value<'gc>> {
        let make = |argument: &Sample| match argument {
            Sample::Text(text) => AvmString::new_utf8_bytes(self.gc(), text).into(),
            Sample::Data(data) => {
                let storage = ByteArrayStorage::from_vec(self.context, data.clone());
                ByteArrayObject::from_storage(self.context, storage).into()
            }
        };
        sample.iter().map(make).collect()
    }

    /// Whether scripts couldn't tell any difference, besides that these are different objects.
    fn is_alike(&self, a: Value<'gc>, b: Value<'gc>) -> bool {
        if let (Value::String(a), Value::String(b)) = (a, b) {
            return a == b;
        }

        let (Some(a), Some(b)) = (self.as_plain_byte_array(a), self.as_plain_byte_array(b)) else {
            return false;
        };
        let (a, b) = (a.storage(), b.storage());
        a.bytes() == b.bytes()
            && a.position() == b.position()
            && a.endian() == b.endian()
            && a.object_encoding() == b.object_encoding()
    }
}

/// Decodes text without any gaps. Every four letters stand for three bytes, and there can only be
/// less at the end.
fn decode_base64(text: &WStr) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(4) {
        return None;
    }

    let sextet = |letter: u16| {
        let letter = u8::try_from(letter).ok()?;
        Some(match letter {
            b'A'..=b'Z' => letter - b'A',
            b'a'..=b'z' => letter - b'a' + 26,
            b'0'..=b'9' => letter - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    };

    let padding = (0..text.len().min(2))
        .take_while(|i| text.get(text.len() - 1 - i) == Some(u16::from(b'=')))
        .count();
    let mut content = Vec::with_capacity(text.len() / 4 * 3);
    let mut bits = 0u32;
    for (i, letter) in text.iter().take(text.len() - padding).enumerate() {
        bits = bits << 6 | u32::from(sextet(letter)?);
        if i % 4 == 3 {
            content.extend_from_slice(&bits.to_be_bytes()[1..]);
            bits = 0;
        }
    }
    if padding > 0 {
        bits <<= 6 * padding;
        content.extend_from_slice(&bits.to_be_bytes()[1..4 - padding]);
    }
    Some(content)
}

const DELTA: u32 = 0x9E37_79B9;

/// Decrypts data with XXTEA. Returns the content with some more bytes at its end, and its length.
fn decrypt(data: &[u8], key: &[u8]) -> Option<(Vec<u8>, usize)> {
    if data.len() < 8 || !data.len().is_multiple_of(4) {
        return None;
    }

    let mut numbers = to_numbers(data);
    let key = to_key(key);
    let last = numbers.len() - 1;
    let mut next = numbers[0];
    for round in (1..=rounds(numbers.len())).rev() {
        let sum = round.wrapping_mul(DELTA);
        for i in (0..=last).rev() {
            let previous = numbers[if i == 0 { last } else { i - 1 }];
            numbers[i] = numbers[i].wrapping_sub(mix(previous, next, sum, i, &key));
            next = numbers[i];
        }
    }

    // This is how the length of the content is told
    let length = numbers[last] as usize;
    let is_possible = (4 * last - 3..=4 * last).contains(&length);
    is_possible.then(|| (to_bytes(&numbers), length))
}

fn encrypt(content: &[u8], key: &[u8]) -> Vec<u8> {
    let mut numbers = to_numbers(content);
    numbers.push(content.len() as u32);
    let key = to_key(key);
    let last = numbers.len() - 1;
    let mut previous = numbers[last];
    for round in 1..=rounds(numbers.len()) {
        let sum = round.wrapping_mul(DELTA);
        for i in 0..=last {
            let next = numbers[if i == last { 0 } else { i + 1 }];
            numbers[i] = numbers[i].wrapping_add(mix(previous, next, sum, i, &key));
            previous = numbers[i];
        }
    }
    to_bytes(&numbers)
}

fn rounds(count: usize) -> u32 {
    6 + 52 / count as u32
}

fn mix(previous: u32, next: u32, sum: u32, i: usize, key: &[u32; 4]) -> u32 {
    let shifted = (previous >> 5 ^ next << 2).wrapping_add(next >> 3 ^ previous << 4);
    let key = key[i & 3 ^ (sum >> 2 & 3) as usize];
    shifted ^ (sum ^ next).wrapping_add(key ^ previous)
}

/// Reads numbers of four bytes. If there are less at the end, the others count as zeros.
fn to_numbers(data: &[u8]) -> Vec<u32> {
    let to_number = |bytes: &[u8]| {
        let mut number = [0; 4];
        number[..bytes.len()].copy_from_slice(bytes);
        u32::from_le_bytes(number)
    };
    data.chunks(4).map(to_number).collect()
}

fn to_key(data: &[u8]) -> [u32; 4] {
    let numbers = to_numbers(data);
    std::array::from_fn(|i| numbers.get(i).copied().unwrap_or(0))
}

fn to_bytes(numbers: &[u32]) -> Vec<u8> {
    numbers.iter().flat_map(|n| n.to_le_bytes()).collect()
}

/// The arguments for a few calls that every decoder of this kind can handle.
fn samples(decoder: Decoder) -> Vec<Vec<Sample>> {
    // Has all possible bytes in each of three places.
    let content: Vec<u8> = (0..=255u8)
        .flat_map(|i| [i, i.wrapping_mul(37), i ^ 0x5A])
        .collect();
    match decoder {
        Decoder::Base64 => [0, 1, 2, 3, content.len()]
            .map(|length| vec![Sample::Text(encode_base64(&content[..length]))])
            .into(),
        Decoder::Xxtea => [(5, 10), (64, 16), (251, 3), (content.len(), 21)]
            .map(|(length, key_length)| {
                let key = &content[100..][..key_length];
                let data = encrypt(&content[..length], key);
                vec![Sample::Data(data), Sample::Data(key.to_vec())]
            })
            .into(),
    }
}

fn encode_base64(content: &[u8]) -> Vec<u8> {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    let encode = |bytes: &[u8]| {
        let byte = |i: usize| u32::from(bytes.get(i).copied().unwrap_or(0));
        let bits = byte(0) << 16 | byte(1) << 8 | byte(2);
        std::array::from_fn::<u8, 4, _>(|i| {
            if i > bytes.len() {
                b'='
            } else {
                LETTERS[(bits >> (18 - 6 * i) & 63) as usize]
            }
        })
    };
    content.chunks(3).flat_map(encode).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::string::WString;

    fn decode(text: &str) -> Option<Vec<u8>> {
        decode_base64(&WString::from_utf8(text))
    }

    #[test]
    fn decodes_base64() {
        for (text, content) in [
            ("", ""),
            ("Zg==", "f"),
            ("Zm8=", "fo"),
            ("Zm9v", "foo"),
            ("Zm9vYg==", "foob"),
            ("Zm9vYmFy", "foobar"),
        ] {
            assert_eq!(decode(text).as_deref(), Some(content.as_bytes()));
            assert_eq!(encode_base64(content.as_bytes()), text.as_bytes());
        }
    }

    #[test]
    fn leaves_everything_unusual_to_the_script() {
        for text in [
            "Zg",
            "Zg=",
            "Zm9v\nZm9v",
            "Zg==Zm9v",
            "=",
            "====",
            "Zm9\u{4E00}",
            "Z===",
        ] {
            assert_eq!(decode(text), None, "{text}");
        }
    }

    #[test]
    fn decrypts_xxtea() {
        // An example that comes with many of the libraries for this
        let data = decode("QncB1C0rHQoZ1eRiPM4dsZtRi9pNrp7sqvX76cFXvrrIHXL6").unwrap();
        let (content, length) = decrypt(&data, b"1234567890").unwrap();
        assert_eq!(&content[..length], "Hello World! 你好，中国！".as_bytes());
        assert_eq!(encrypt(&content[..length], b"1234567890"), data);
    }

    #[test]
    fn notices_a_wrong_key() {
        let data = encrypt(b"Some text", b"key");
        assert!(decrypt(&data, b"key").is_some());
        assert!(decrypt(&data, b"another").is_none());
        assert!(decrypt(&data[1..], b"key").is_none());
        assert!(decrypt(b"", b"key").is_none());
    }
}
