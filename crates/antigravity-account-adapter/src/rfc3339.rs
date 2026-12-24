//! A pure, dependency-free RFC 3339 parser: `YYYY-MM-DDTHH:MM:SS[.fraction](Z|±HH:MM)`.
use crate::AntigravityAdapterError as Error;

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Cursor<'_> {
    fn next(&mut self) -> Option<u8> {
        let byte = self.bytes.get(self.position).copied();
        self.position += usize::from(byte.is_some());
        byte
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn digit(&mut self) -> Result<u32, Error> {
        match self.next() {
            Some(byte @ b'0'..=b'9') => Ok(u32::from(byte - b'0')),
            Some(_) | None => Err(Error::InvalidTimestamp),
        }
    }

    fn number(&mut self, digits: usize) -> Result<u32, Error> {
        (0..digits).try_fold(0, |value, _| Ok(value * 10 + self.digit()?))
    }

    fn expect(&mut self, accepted: &[u8]) -> Result<u8, Error> {
        match self.next() {
            Some(byte) if accepted.contains(&byte) => Ok(byte),
            Some(_) | None => Err(Error::InvalidTimestamp),
        }
    }

    fn at_end(&self) -> bool {
        self.position == self.bytes.len()
    }
}

/// Gregorian leap years: every fourth year, except centuries not divisible by 400.
pub(crate) const fn is_leap_year(year: u32) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

const fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to a valid proleptic Gregorian date (Hinnant's algorithm).
fn days_from_civil(year: u32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let shifted_month = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Milliseconds within the second from the fraction's first three digits; later digits
/// are validated and truncated.
fn fraction_ms(cursor: &mut Cursor<'_>) -> Result<i64, Error> {
    if cursor.peek() != Some(b'.') {
        return Ok(0);
    }
    cursor.next();
    let mut ms = 0;
    let mut digits = 0_usize;
    while cursor.peek().is_some_and(|byte| byte.is_ascii_digit()) {
        let digit = i64::from(cursor.digit()?);
        if digits < 3 {
            ms = ms * 10 + digit;
        }
        digits += 1;
    }
    if digits == 0 {
        return Err(Error::InvalidTimestamp);
    }
    for _ in digits..3 {
        ms *= 10;
    }
    Ok(ms)
}

/// Seconds east of UTC: `Z` is zero, `+HH:MM` is positive and `-HH:MM` negative.
fn offset_seconds(cursor: &mut Cursor<'_>) -> Result<i64, Error> {
    match cursor.expect(b"Zz+-")? {
        b'Z' | b'z' => Ok(0),
        sign => {
            let hours = cursor.number(2)?;
            cursor.expect(b":")?;
            let minutes = cursor.number(2)?;
            if hours > 23 || minutes > 59 {
                return Err(Error::InvalidTimestamp);
            }
            let magnitude = i64::from(hours * 3_600 + minutes * 60);
            Ok(if sign == b'-' { -magnitude } else { magnitude })
        }
    }
}

/// Parse an RFC 3339 date-time into Unix milliseconds. A local time with offset
/// `+HH:MM` lies ahead of UTC, so the offset is subtracted; `-HH:MM` is added.
pub fn parse_rfc3339_unix_ms(text: &str) -> Result<i64, Error> {
    let mut cursor = Cursor {
        bytes: text.as_bytes(),
        position: 0,
    };
    let year = cursor.number(4)?;
    cursor.expect(b"-")?;
    let month = cursor.number(2)?;
    cursor.expect(b"-")?;
    let day = cursor.number(2)?;
    cursor.expect(b"Tt")?;
    let hour = cursor.number(2)?;
    cursor.expect(b":")?;
    let minute = cursor.number(2)?;
    cursor.expect(b":")?;
    let second = cursor.number(2)?;
    let ms = fraction_ms(&mut cursor)?;
    let offset = offset_seconds(&mut cursor)?;
    if !cursor.at_end()
        || !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        // 60 is a positive leap second; it lands on the following second.
        || second > 60
    {
        return Err(Error::InvalidTimestamp);
    }
    let local_seconds =
        days_from_civil(year, month, day) * 86_400 + i64::from(hour * 3_600 + minute * 60 + second);
    Ok((local_seconds - offset) * 1_000 + ms)
}

#[cfg(test)]
#[path = "rfc3339_test.rs"]
mod tests;
