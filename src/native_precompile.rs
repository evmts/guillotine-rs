//! Run the precompiles for the native engine with the REVM library this crate
//! already links. The Zig dispatcher decides which addresses are active and
//! copies each output into the transaction arena before the next call.

use revm::{
    precompile::{PrecompileSpecId, Precompiles},
    primitives::{Address, Bytes},
};
use std::{cell::RefCell, panic::catch_unwind, slice};

// These tags match RunStatus in vendor/primitives/precompiles/root.zig.
const SUCCESS: u8 = 0;
const OUT_OF_GAS: u8 = 1;
const FAILED: u8 = 2;
const REVERTED: u8 = 3;
const INVALID_ARGUMENT: u8 = 4;

thread_local! {
    // Execution is synchronous, so one slot per thread covers nested calls.
    static OUTPUT: RefCell<Bytes> = const { RefCell::new(Bytes::new()) };
    static ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The message of the last failed precompile on this thread.
pub(crate) fn take_error() -> Option<String> {
    ERROR.with(|slot| slot.borrow_mut().take())
}

// These tags match precompileFork in vendor/primitives/precompiles/root.zig.
fn fork(tag: u8) -> Option<PrecompileSpecId> {
    Some(match tag {
        0 => PrecompileSpecId::HOMESTEAD,
        1 => PrecompileSpecId::BYZANTIUM,
        2 => PrecompileSpecId::ISTANBUL,
        3 => PrecompileSpecId::BERLIN,
        4 => PrecompileSpecId::CANCUN,
        5 => PrecompileSpecId::PRAGUE,
        6 => PrecompileSpecId::OSAKA,
        _ => return None,
    })
}

/// Execute one precompile. On success `gas_used` and `output_len` describe the
/// result held for `guillotine_rs_precompile_output`.
#[no_mangle]
unsafe extern "C" fn guillotine_rs_precompile_run(
    fork_tag: u8,
    address: *const u8,
    input: *const u8,
    input_len: usize,
    gas_limit: u64,
    gas_used: *mut u64,
    output_len: *mut usize,
) -> u8 {
    if address.is_null()
        || gas_used.is_null()
        || output_len.is_null()
        || input_len > isize::MAX as usize
        || (input.is_null() && input_len != 0)
    {
        return INVALID_ARGUMENT;
    }
    // SAFETY: the caller provides a 20-byte address and readable input.
    let address = Address::from_slice(unsafe { slice::from_raw_parts(address, 20) });
    let input = if input_len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(input, input_len) }
    };
    let Some(precompile) = fork(fork_tag).and_then(|spec| Precompiles::new(spec).get(&address))
    else {
        return INVALID_ARGUMENT;
    };
    // A panic must not unwind into Zig.
    let result = match catch_unwind(|| precompile.execute(input, gas_limit)) {
        Ok(Ok(result)) if result.gas_used <= gas_limit => result,
        Ok(Ok(_)) => return OUT_OF_GAS,
        Ok(Err(error)) if error.is_oog() => return OUT_OF_GAS,
        Ok(Err(error)) => {
            ERROR.with(|slot| *slot.borrow_mut() = Some(error.to_string()));
            return FAILED;
        }
        Err(_) => {
            ERROR.with(|slot| *slot.borrow_mut() = Some("precompile panicked".into()));
            return FAILED;
        }
    };
    // SAFETY: both result pointers are nonnull and exclusively writable.
    unsafe {
        gas_used.write(result.gas_used);
        output_len.write(result.bytes.len());
    }
    OUTPUT.with(|slot| *slot.borrow_mut() = result.bytes);
    if result.reverted {
        REVERTED
    } else {
        SUCCESS
    }
}

/// Copy the held output and release it. `len` must be the reported length.
#[no_mangle]
unsafe extern "C" fn guillotine_rs_precompile_output(output: *mut u8, len: usize) -> bool {
    let held = OUTPUT.with(|slot| std::mem::take(&mut *slot.borrow_mut()));
    if held.len() != len || (output.is_null() && len != 0) {
        return false;
    }
    if len != 0 {
        // SAFETY: the caller provides len writable bytes outside `held`.
        unsafe { output.copy_from_nonoverlapping(held.as_ptr(), len) };
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    const IDENTITY: [u8; 20] = {
        let mut address = [0; 20];
        address[19] = 4;
        address
    };

    fn run(fork: u8, address: u8, input: &[u8], gas: u64) -> (u8, u64, usize) {
        let mut target = [0; 20];
        target[19] = address;
        let (mut used, mut len) = (u64::MAX, usize::MAX);
        // SAFETY: every pointer refers to a live buffer of the stated size.
        let status = unsafe {
            guillotine_rs_precompile_run(
                fork,
                target.as_ptr(),
                input.as_ptr(),
                input.len(),
                gas,
                &mut used,
                &mut len,
            )
        };
        (status, used, len)
    }

    #[test]
    fn copies_the_output_once() {
        assert_eq!(run(6, 4, b"abc", 18), (SUCCESS, 18, 3));
        let mut out = [0; 3];
        // SAFETY: out is writable for three bytes.
        unsafe {
            assert!(guillotine_rs_precompile_output(out.as_mut_ptr(), 3));
            assert!(!guillotine_rs_precompile_output(out.as_mut_ptr(), 3));
        }
        assert_eq!(&out, b"abc");
    }

    #[test]
    fn rejects_a_mismatched_output_length() {
        assert_eq!(run(6, 4, b"abc", 18).0, SUCCESS);
        let mut out = [7; 4];
        // SAFETY: out is writable for four bytes.
        assert!(!unsafe { guillotine_rs_precompile_output(out.as_mut_ptr(), 4) });
        assert_eq!(out, [7; 4]);
    }

    #[test]
    fn empty_output_accepts_a_null_buffer() {
        assert_eq!(run(6, 4, &[], 15), (SUCCESS, 15, 0));
        // SAFETY: a zero-length copy never writes.
        assert!(unsafe { guillotine_rs_precompile_output(ptr::null_mut(), 0) });
        assert_eq!(run(6, 4, &[1], 18).0, SUCCESS);
        // SAFETY: null is rejected before any write.
        assert!(!unsafe { guillotine_rs_precompile_output(ptr::null_mut(), 1) });
    }

    #[test]
    fn gas_exhaustion_leaves_the_results_untouched() {
        take_error();
        assert_eq!(run(6, 4, b"abc", 17), (OUT_OF_GAS, u64::MAX, usize::MAX));
        assert_eq!(take_error(), None);
    }

    #[test]
    fn failure_text_is_taken_once() {
        assert_eq!(run(2, 9, &[0; 212], 1000).0, FAILED);
        assert_eq!(
            take_error().as_deref(),
            Some("wrong input length for blake2")
        );
        assert_eq!(take_error(), None);
    }

    #[test]
    fn each_fork_tag_selects_its_own_set() {
        for (tag, last) in [(0, 4), (1, 8), (2, 9), (3, 9), (4, 10), (5, 17), (6, 17)] {
            assert_ne!(run(tag, last, &[], u64::MAX).0, INVALID_ARGUMENT);
            assert_eq!(run(tag, last + 1, &[], u64::MAX).0, INVALID_ARGUMENT);
        }
        assert_eq!(run(7, 4, &[], u64::MAX).0, INVALID_ARGUMENT);
    }

    #[test]
    fn modexp_price_follows_the_fork() {
        // EIP-198, EIP-2565 and EIP-7883 minimums for empty operands.
        for (tag, cost) in [(1, 0), (3, 200), (6, 500)] {
            assert_eq!(run(tag, 5, &[], 1_000), (SUCCESS, cost, 0));
        }
    }

    #[test]
    fn full_width_modexp_does_not_abort_the_process() {
        let mut input = [0; 120];
        for end in [31, 63, 95] {
            input[end] = 8;
        }
        input[96..].fill(0xff);
        input[111] = 0xfe;
        assert_eq!(run(1, 5, &input, u64::MAX).0, SUCCESS);
    }

    #[test]
    fn null_and_oversized_arguments_are_rejected() {
        let (mut used, mut len) = (0, 0);
        let (used, len): (*mut u64, *mut usize) = (&mut used, &mut len);
        let id = IDENTITY.as_ptr();
        for (address, input, size, used, len) in [
            (ptr::null(), id, 1, used, len),
            (id, ptr::null(), 1, used, len),
            (id, id, usize::MAX, used, len),
            (id, id, 1, ptr::null_mut(), len),
            (id, id, 1, used, ptr::null_mut()),
        ] {
            // SAFETY: invalid arguments return before any access.
            let status =
                unsafe { guillotine_rs_precompile_run(6, address, input, size, 99, used, len) };
            assert_eq!(status, INVALID_ARGUMENT);
        }
    }

    #[test]
    fn threads_keep_separate_results() {
        assert_eq!(run(6, 4, b"main", 18).0, SUCCESS);
        std::thread::spawn(|| assert_eq!(run(6, 4, b"other", 18).0, SUCCESS))
            .join()
            .unwrap();
        let mut out = [0; 4];
        // SAFETY: out is writable for four bytes.
        assert!(unsafe { guillotine_rs_precompile_output(out.as_mut_ptr(), 4) });
        assert_eq!(&out, b"main");
    }
}
