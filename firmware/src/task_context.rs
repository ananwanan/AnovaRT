// SPDX-License-Identifier: Apache-2.0
//! Static stack ownership and Cortex-M frame validation shared by task profiles.

use anova_cortex_m::context;
use anova_kernel::task::stack::Stack;

pub(crate) struct Context {
    pub stack: Stack,
    pub sp: usize,
    _entry: context::Entry,
    _argument: u32,
}

impl Context {
    pub fn new(stack: Stack, entry: context::Entry, exit: context::Exit, argument: u32) -> Self {
        let sp = stack.top() - context::FRAME_BYTES;
        // SAFETY: Stack construction guarantees alignment and room for the
        // basic frame. The exclusive loan has never been used for execution.
        unsafe { context::write_initial(stack.pointer(sp), entry, exit, argument) };
        Self {
            stack,
            sp,
            _entry: entry,
            _argument: argument,
        }
    }

    pub fn valid(&self, sp: usize) -> bool {
        if !self.stack.fits(sp, context::FRAME_BYTES) || !self.stack.canary_intact() {
            return false;
        }
        // SAFETY: The checked frame is either built by new or stacked by
        // hardware on exception entry. Only the hardware words are read.
        let bytes = unsafe {
            context::frame_bytes(self.stack.pointer(sp), anova_board::memory::code_range())
        };
        bytes.is_some_and(|size| self.stack.fits(sp, size))
    }
}
