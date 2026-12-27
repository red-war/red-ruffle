mod blocks;
mod dce;
mod dse;
mod fusion;
mod nop_remover;
mod peephole;
mod searches;
mod type_aware;

use crate::avm2::activation::Activation;
use crate::avm2::error::Error;
use crate::avm2::method::{Method, ResolvedParamConfig};
use crate::avm2::op::Op;
use crate::avm2::verify::Exception;

use fnv::FnvHashSet;
use std::cell::Cell;

/// Run all the optimizer passes on the given code. This method should be
/// run regardless of whether or not the "disable AVM2 optimizer" player option
/// is on. It will not perform observable optimizations if the "disable
/// AVM2 optimizer" player option is off.
pub fn optimize<'gc>(
    activation: &mut Activation<'_, 'gc>,
    method: Method<'gc>,
    code: &mut Vec<Op<'gc>>,
    method_exceptions: &mut [Exception<'gc>],
    resolved_parameters: &[ResolvedParamConfig<'gc>],
    mut jump_targets: FnvHashSet<usize>,
) -> Result<(), Error<'gc>> {
    let code_slice = Cell::from_mut(code.as_mut_slice());
    let code_slice = code_slice.as_slice_of_cells();

    let sets_local_0 = determine_sets_local_0(code_slice);

    // We run the preprocess peephole before assembling blocks because it removes
    // zero-length jumps, which usually reduces the number of blocks in obfuscated code.
    peephole::preprocess_peephole(code_slice);

    type_aware::type_aware_optimize(
        activation,
        method,
        code_slice,
        method_exceptions,
        resolved_parameters,
        &mut jump_targets,
        sets_local_0,
    )?;

    peephole::push_scope_removal_peephole(code_slice);
    peephole::swap_removal_peephole(code_slice, &jump_targets);
    peephole::postprocess_peephole(code_slice, &jump_targets);

    dse::eliminate_dead_stores(
        activation,
        method,
        code_slice,
        method_exceptions,
        &jump_targets,
        sets_local_0,
    );

    peephole::postprocess_peephole(code_slice, &jump_targets);

    dce::eliminate_dead_code(code_slice, &jump_targets);

    // There can be fewer jumps now, so more of the ops belong together
    type_aware::recalculate_jump_targets(code_slice, method_exceptions, &mut jump_targets);
    peephole::postprocess_peephole(code_slice, &jump_targets);
    dce::eliminate_dead_code(code_slice, &jump_targets);

    nop_remover::remove_nops(code, method_exceptions);

    if activation.avm2().optimizer_settings().early_binding_enabled {
        searches::find_searches(activation.gc(), code);
        fusion::fuse_ops(code);
    }

    Ok(())
}

fn determine_sets_local_0(ops: &[Cell<Op>]) -> bool {
    for op in ops {
        match op.get() {
            Op::SetLocal { index }
            | Op::Kill { index }
            | Op::DecLocal { index }
            | Op::DecLocalI { index }
            | Op::IncLocal { index }
            | Op::IncLocalI { index }
                if index == 0 =>
            {
                return true;
            }
            Op::HasNext2 {
                object_register,
                index_register,
            } if object_register == 0 || index_register == 0 => {
                return true;
            }
            _ => {}
        }
    }

    false
}
