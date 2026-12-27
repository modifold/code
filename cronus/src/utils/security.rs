use subtle::ConstantTimeEq;

/// Constant-time string equality check to prevent timing side-channels on secrets.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
	let ab = a.as_bytes();
	let bb = b.as_bytes();
	ab.len() == bb.len() && bool::from(ab.ct_eq(bb))
}