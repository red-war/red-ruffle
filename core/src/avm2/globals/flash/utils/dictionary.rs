//! `flash.utils.Dictionary` native methods

use crate::avm2::activation::Activation;
use crate::avm2::error::Error;
use crate::avm2::function::FunctionArgs;
use crate::avm2::value::Value;

pub use crate::avm2::object::dictionary_allocator;

pub fn use_weak_keys<'gc>(
    activation: &mut Activation<'_, 'gc>,
    this: Value<'gc>,
    _args: FunctionArgs<'_, 'gc>,
) -> Result<Value<'gc>, Error<'gc>> {
    let this = this.as_object().unwrap();
    let this = this.as_dictionary_object().unwrap();

    this.use_weak_keys(activation.gc());

    Ok(Value::Undefined)
}
