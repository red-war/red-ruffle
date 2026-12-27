use crate::avm2::op::Op;

/// Has ops do the work of the next one as well, for pairs that make up a large
/// part of most methods. The second op stays where it is, in case that there are
/// jumps to it.
///
/// This has to come after all passes that look at the code, except for those that
/// know about the resulting ops.
pub fn fuse_ops(code: &mut [Op<'_>]) {
    for i in 1..code.len() {
        let Op::GetSlot { index } = code[i] else {
            continue;
        };
        let Ok(index) = u32::try_from(index) else {
            continue;
        };
        match code[i - 1] {
            Op::GetLocal { index: local } => code[i - 1] = Op::GetSlotOfLocal { local, index },
            Op::GetScriptGlobals { script } => {
                code[i - 1] = Op::GetSlotOfGlobals { script, index };
            }
            _ => {}
        }
    }
}
