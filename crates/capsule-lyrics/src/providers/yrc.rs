use crate::{Error, http::MAX_RESPONSE_BYTES};
use std::fmt::Write;

pub(super) fn enhanced_lrc(input: &str) -> Result<String, Error> {
    if input.len() > MAX_RESPONSE_BYTES {
        return Err(Error::TooLarge);
    }
    let mut output = String::new();
    for raw in input.lines().filter(|line| line.starts_with('[')) {
        let (header, mut rest) = raw[1..]
            .split_once(']')
            .ok_or(Error::Invalid("YRC line header"))?;
        let (start, duration) = header
            .split_once(',')
            .ok_or(Error::Invalid("YRC line time"))?;
        let start = number(start)?;
        let end = start
            .checked_add(number(duration)?)
            .ok_or(Error::Invalid("YRC line end"))?;
        let _ = write!(output, "[{}]", timestamp(start));
        let mut previous = start;
        while !rest.is_empty() {
            let (tag, tail) = rest
                .strip_prefix('(')
                .and_then(|rest| rest.split_once(')'))
                .ok_or(Error::Invalid("YRC word header"))?;
            let mut fields = tag.split(',');
            let time = number(fields.next().ok_or(Error::Invalid("YRC word time"))?)?;
            let _duration = number(fields.next().ok_or(Error::Invalid("YRC word duration"))?)?;
            let _flags = number(fields.next().ok_or(Error::Invalid("YRC word flags"))?)?;
            if fields.next().is_some() || time < previous || time > end {
                return Err(Error::Invalid("YRC word order"));
            }
            let next = tail.find('(').unwrap_or(tail.len());
            let _ = write!(output, "<{}>{}", timestamp(time), &tail[..next]);
            if output.len() > MAX_RESPONSE_BYTES {
                return Err(Error::TooLarge);
            }
            previous = time;
            rest = &tail[next..];
        }
        output.push('\n');
    }
    if output.is_empty() {
        return Err(Error::Invalid("No YRC lines"));
    }
    Ok(output)
}

fn number(value: &str) -> Result<u64, Error> {
    value.parse().map_err(|_| Error::Invalid("YRC timestamp"))
}

fn timestamp(ms: u64) -> String {
    format!("{:02}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}
