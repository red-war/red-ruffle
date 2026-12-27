//! What native functions do besides returning a value, see `crate::avm2::memo`

use crate::avm2::method::NativeMethodImpl;
use fnv::FnvHashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// The result only depends on the arguments and the receiver, as long as these aren't objects.
    /// (The receiver can also be the class that a static function belongs to.)
    Nothing,

    /// The only difference to `Nothing` is that the result is a random number. These functions know
    /// about being watched, see `Avm2::fixed_random_number`.
    Random,

    /// Reads the contents of the receiver. Objects given as arguments are only compared.
    ReadsReceiver,

    /// Like `ReadsReceiver`, but without looking into the prototypes for what isn't there.
    ReadsOnlyReceiver,

    /// Reads the contents of the receiver and the arguments, and returns a new object.
    Copies,

    /// Returns a new object. That's the only difference to `Nothing`.
    Creates,

    /// Reads or changes the contents of the receiver, and doesn't look into the arguments.
    ChangesReceiver,

    /// Puts the elements of the receiver in order. The arguments tell how, such as by which
    /// properties to compare them. Returns the receiver or a new array.
    SortsReceiver,
}

const NOTHING: &[&str] = &[
    "class::get_prototype",
    "int::to_exponential",
    "int::to_fixed",
    "int::to_precision",
    "int::to_string",
    "int::value_of",
    "is_finite",
    "is_na_n",
    "math::abs",
    "math::acos",
    "math::asin",
    "math::atan",
    "math::atan2",
    "math::ceil",
    "math::cos",
    "math::exp",
    "math::floor",
    "math::log",
    "math::max",
    "math::min",
    "math::pow",
    "math::round",
    "math::sin",
    "math::sqrt",
    "math::tan",
    "number::_convert",
    "number::abs",
    "number::acos",
    "number::asin",
    "number::atan",
    "number::atan2",
    "number::ceil",
    "number::cos",
    "number::exp",
    "number::floor",
    "number::log",
    "number::max",
    "number::min",
    "number::pow",
    "number::round",
    "number::sin",
    "number::sqrt",
    "number::tan",
    "number::to_string",
    "number::value_of",
    "parse_float",
    "parse_int",
    "string::char_at",
    "string::char_code_at",
    "string::concat",
    "string::from_char_code",
    "string::get_length",
    "string::index_of",
    "string::last_index_of",
    "string::replace",
    "string::slice",
    "string::substr",
    "string::substring",
    "string::to_lower_case",
    "string::to_upper_case",
    "uint::to_exponential",
    "uint::to_fixed",
    "uint::to_precision",
    "uint::to_string",
    "uint::value_of",
];

const RANDOM: &[&str] = &["math::random", "number::random"];

const READS_RECEIVER: &[&str] = &[
    "array::_index_of",
    "array::_last_index_of",
    "vector_double::index_of",
    "vector_double::last_index_of",
    "vector_int::index_of",
    "vector_int::last_index_of",
    "vector_object::index_of",
    "vector_object::last_index_of",
    "vector_uint::index_of",
    "vector_uint::last_index_of",
];

const READS_ONLY_RECEIVER: &[&str] = &[
    "array::get_length",
    "object::has_own_property",
    "object::property_is_enumerable",
    "vector_double::get_fixed",
    "vector_double::get_length",
    "vector_int::get_fixed",
    "vector_int::get_length",
    "vector_object::get_fixed",
    "vector_object::get_length",
    "vector_uint::get_fixed",
    "vector_uint::get_length",
];

const COPIES: &[&str] = &[
    "array::concat",
    "array::slice",
    "vector_double::slice",
    "vector_int::slice",
    "vector_object::slice",
    "vector_uint::slice",
];

const CREATES: &[&str] = &["string::split"];

const CHANGES_RECEIVER: &[&str] = &[
    "array::insert_at",
    "array::pop",
    "array::push",
    "array::remove_at",
    "array::reverse",
    "array::set_length",
    "array::shift",
    "array::unshift",
    "flash::utils::byte_array::clear",
    "flash::utils::byte_array::get_bytes_available",
    "flash::utils::byte_array::get_endian",
    "flash::utils::byte_array::get_length",
    "flash::utils::byte_array::get_position",
    "flash::utils::byte_array::read_boolean",
    "flash::utils::byte_array::read_byte",
    "flash::utils::byte_array::read_double",
    "flash::utils::byte_array::read_float",
    "flash::utils::byte_array::read_int",
    "flash::utils::byte_array::read_multi_byte",
    "flash::utils::byte_array::read_short",
    "flash::utils::byte_array::read_unsigned_byte",
    "flash::utils::byte_array::read_unsigned_int",
    "flash::utils::byte_array::read_unsigned_short",
    "flash::utils::byte_array::read_utf",
    "flash::utils::byte_array::read_utf_bytes",
    "flash::utils::byte_array::set_endian",
    "flash::utils::byte_array::set_length",
    "flash::utils::byte_array::set_position",
    "flash::utils::byte_array::to_string",
    "flash::utils::byte_array::write_boolean",
    "flash::utils::byte_array::write_byte",
    "flash::utils::byte_array::write_double",
    "flash::utils::byte_array::write_float",
    "flash::utils::byte_array::write_int",
    "flash::utils::byte_array::write_multi_byte",
    "flash::utils::byte_array::write_short",
    "flash::utils::byte_array::write_unsigned_int",
    "flash::utils::byte_array::write_utf",
    "flash::utils::byte_array::write_utf_bytes",
    "vector_double::insert_at",
    "vector_double::vector_double_initializer",
    "vector_double::pop",
    "vector_double::push",
    "vector_double::remove_at",
    "vector_double::reverse",
    "vector_double::set_fixed",
    "vector_double::set_length",
    "vector_double::shift",
    "vector_double::unshift",
    "vector_int::insert_at",
    "vector_int::vector_int_initializer",
    "vector_int::pop",
    "vector_int::push",
    "vector_int::remove_at",
    "vector_int::reverse",
    "vector_int::set_fixed",
    "vector_int::set_length",
    "vector_int::shift",
    "vector_int::unshift",
    "vector_object::insert_at",
    "vector_object::vector_object_initializer",
    "vector_object::pop",
    "vector_object::push",
    "vector_object::remove_at",
    "vector_object::reverse",
    "vector_object::set_fixed",
    "vector_object::set_length",
    "vector_object::shift",
    "vector_object::unshift",
    "vector_uint::insert_at",
    "vector_uint::vector_uint_initializer",
    "vector_uint::pop",
    "vector_uint::push",
    "vector_uint::remove_at",
    "vector_uint::reverse",
    "vector_uint::set_fixed",
    "vector_uint::set_length",
    "vector_uint::shift",
    "vector_uint::unshift",
];

const SORTS_RECEIVER: &[&str] = &["array::sort", "array::sort_on"];

/// Finds the native functions that can be allowed while a method is being watched. They are
/// returned by their addresses, given a table of all functions and one of their paths.
pub fn known_effects(
    names: &[&str],
    functions: &[Option<NativeMethodImpl>],
) -> FnvHashMap<usize, Effect> {
    let effects: FnvHashMap<&str, Effect> = [
        (NOTHING, Effect::Nothing),
        (RANDOM, Effect::Random),
        (READS_RECEIVER, Effect::ReadsReceiver),
        (READS_ONLY_RECEIVER, Effect::ReadsOnlyReceiver),
        (COPIES, Effect::Copies),
        (CREATES, Effect::Creates),
        (CHANGES_RECEIVER, Effect::ChangesReceiver),
        (SORTS_RECEIVER, Effect::SortsReceiver),
    ]
    .into_iter()
    .flat_map(|(names, effect)| names.iter().map(move |name| (*name, effect)))
    .collect();
    debug_assert!(effects.keys().all(|name| names.contains(name)));

    names
        .iter()
        .zip(functions)
        .filter_map(|(name, function)| Some(((*function)? as usize, *effects.get(name)?)))
        .collect()
}
