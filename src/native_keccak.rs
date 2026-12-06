use keccak_asm::Keccak256;
use std::{ffi::c_uint, slice};

const HASH_LEN: usize = 32;

// These return codes and parameter widths match keccak_wrapper.h on supported targets.
const SUCCESS: c_uint = 0;
const INVALID_INPUT: c_uint = 1;
const INVALID_OUTPUT_SIZE: c_uint = 2;

#[no_mangle]
unsafe extern "C" fn keccak256(
    input: *const u8,
    input_len: usize,
    output: *mut u8,
    output_len: usize,
) -> c_uint {
    if input_len > isize::MAX as usize || output.is_null() || (input.is_null() && input_len != 0) {
        return INVALID_INPUT;
    }
    if output_len < HASH_LEN {
        return INVALID_OUTPUT_SIZE;
    }
    // The C caller provides readable input and writable output of the given lengths.
    let input = if input_len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(input, input_len) }
    };
    let hash = Keccak256::digest(input);
    unsafe { output.copy_from_nonoverlapping(hash.as_ptr(), HASH_LEN) };
    SUCCESS
}

#[no_mangle]
unsafe extern "C" fn keccak256_batch(
    inputs: *const *const u8,
    input_lens: *const usize,
    outputs: *const *mut u8,
    count: usize,
) -> c_uint {
    if count == 0 {
        return SUCCESS;
    }
    if count > isize::MAX as usize / size_of::<usize>()
        || inputs.is_null()
        || input_lens.is_null()
        || outputs.is_null()
    {
        return INVALID_INPUT;
    }
    // Each array has count elements and each output holds one 32-byte hash.
    for index in 0..count {
        let result = unsafe {
            keccak256(
                *inputs.add(index),
                *input_lens.add(index),
                *outputs.add(index),
                HASH_LEN,
            )
        };
        if result != SUCCESS {
            return result;
        }
    }
    SUCCESS
}

#[no_mangle]
extern "C" fn keccak256_output_size() -> usize {
    HASH_LEN
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    #[test]
    fn impossible_lengths_leave_output_untouched() {
        let input = [1u8];
        let mut out = [0xa5; 32];
        for len in [isize::MAX as usize + 1, usize::MAX] {
            unsafe {
                assert_eq!(
                    keccak256(input.as_ptr(), len, out.as_mut_ptr(), 32),
                    INVALID_INPUT
                );
                assert_eq!(
                    keccak256_batch(&input.as_ptr(), &1, &out.as_mut_ptr(), len),
                    INVALID_INPUT
                );
            }
            assert_eq!(out, [0xa5; 32]);
        }
    }

    #[test]
    fn output_size_is_32() {
        assert_eq!(keccak256_output_size(), 32);
    }

    #[test]
    fn keccak256_rejects_null_and_short_buffers() {
        let mut out = [0u8; 32];
        let input = b"abc";

        unsafe {
            assert_eq!(
                keccak256(input.as_ptr(), input.len(), ptr::null_mut(), 32),
                INVALID_INPUT
            );
            assert_eq!(
                keccak256(ptr::null(), 1, out.as_mut_ptr(), 32),
                INVALID_INPUT
            );
            assert_eq!(
                keccak256(input.as_ptr(), input.len(), out.as_mut_ptr(), 31),
                INVALID_OUTPUT_SIZE
            );
        }
    }

    #[test]
    fn keccak256_hashes_empty_even_with_null_input_ptr() {
        let mut out = [0u8; 32];
        let status = unsafe { keccak256(ptr::null(), 0, out.as_mut_ptr(), out.len()) };
        assert_eq!(status, SUCCESS);
        assert_eq!(out, revm::primitives::KECCAK_EMPTY.0);
    }

    #[test]
    fn keccak256_batch_handles_empty_null_valid_and_partial_errors() {
        unsafe {
            assert_eq!(
                keccak256_batch(ptr::null(), ptr::null(), ptr::null(), 0),
                SUCCESS
            );
            assert_eq!(
                keccak256_batch(ptr::null(), ptr::null(), ptr::null(), 1),
                INVALID_INPUT
            );
        }

        let in0: &[u8] = b"";
        let in1: &[u8] = b"abc";
        let mut out0 = [0u8; 32];
        let mut out1 = [0u8; 32];
        let inputs = [in0.as_ptr(), in1.as_ptr()];
        let lens = [in0.len(), in1.len()];
        let outputs = [out0.as_mut_ptr(), out1.as_mut_ptr()];

        let status =
            unsafe { keccak256_batch(inputs.as_ptr(), lens.as_ptr(), outputs.as_ptr(), 2) };
        assert_eq!(status, SUCCESS);
        assert_eq!(out0, revm::primitives::KECCAK_EMPTY.0);
        assert_eq!(
            out1,
            revm::primitives::b256!(
                "4e03657aea45a94fc7d47ba826c8d667c0d1e6e33a64a036ec44f58fa12d6c45"
            )
            .0
        );

        let bad_outputs = [out0.as_mut_ptr(), ptr::null_mut()];
        let bad_status =
            unsafe { keccak256_batch(inputs.as_ptr(), lens.as_ptr(), bad_outputs.as_ptr(), 2) };
        assert_eq!(bad_status, INVALID_INPUT);
    }
}
