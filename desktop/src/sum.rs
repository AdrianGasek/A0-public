/// The host is the sole writer and never resizes the committed buffer.
/// The first successful write establishes both the sum and this bound.
pub fn replacement(
    data: &[i64],
    sum: i64,
    magnitude: Option<u128>,
    index: usize,
    value: i64,
) -> Result<(i64, u128), &'static str> {
    let old = *data.get(index).ok_or("E_BOUNDS")?;
    if data.len() > 1_000_000 {
        return Err("E_LIMIT");
    }
    // Even a million copies of MIN have combined magnitude below 2^83.
    let abs = |x: i64| u128::from(x.unsigned_abs());
    if let Some(bound) = magnitude {
        let next = bound - abs(old) + abs(value);
        // Every prefix and the sum excluding the replaced item fit.
        if next <= i64::MAX as u128 {
            let total = sum
                .checked_sub(old)
                .and_then(|n| n.checked_add(value))
                .ok_or("E_ARITH")?;
            return Ok((total, next));
        }
    }
    let mut total = 0i64;
    let mut bound = 0;
    for (i, &item) in data.iter().enumerate() {
        let x = if i == index { value } else { item };
        total = total.checked_add(x).ok_or("E_ARITH")?;
        bound += abs(x);
    }
    Ok((total, bound))
}
