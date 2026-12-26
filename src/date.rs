//! Textos de data. Quem chama passa o fuso.
use chrono::{DateTime, Datelike, TimeZone, Timelike};

const WEEKDAYS: [&str; 7] = ["dom", "seg", "ter", "qua", "qui", "sex", "sáb"];

/// `sáb, 27/12 às 14:30`; o ano só aparece quando não é o atual.
pub fn date_time<Tz: TimeZone>(unix: i64, current_year: i32, tz: &Tz) -> Option<String> {
    let d = tz.timestamp_opt(unix, 0).single()?.naive_local();
    let year = if d.year() == current_year { String::new() } else { format!("/{}", d.year()) };
    let weekday = WEEKDAYS[d.weekday().num_days_from_sunday() as usize];
    Some(format!("{weekday}, {:02}/{:02}{year} às {:02}:{:02}", d.day(), d.month(), d.hour(), d.minute()))
}

pub fn premiere(year: Option<i32>, month: Option<u32>, day: Option<u32>) -> Option<String> {
    let year = year?;
    Some(match (month, day) {
        (Some(m), Some(d)) => format!("{d:02}/{m:02}/{year}"),
        (Some(m), None) => format!("{m:02}/{year}"),
        (None, _) => year.to_string(),
    })
}

pub fn day<Tz: TimeZone>(unix: i64, tz: &Tz) -> Option<String> {
    let d = tz.timestamp_opt(unix, 0).single()?.naive_local();
    Some(format!("{:02}/{:02}/{}", d.day(), d.month(), d.year()))
}

/// Data de um `airDateUtc` do ani.zip.
pub fn air_date<Tz: TimeZone>(utc: &str, tz: &Tz) -> Option<String> {
    let d = DateTime::parse_from_rfc3339(utc).ok()?.with_timezone(tz).naive_local();
    Some(format!("{:02}/{:02}/{}", d.day(), d.month(), d.year()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn brt() -> FixedOffset {
        FixedOffset::west_opt(3 * 3600).unwrap()
    }

    fn unix(utc: &str) -> i64 {
        DateTime::parse_from_rfc3339(utc).unwrap().timestamp()
    }

    #[test]
    fn data_e_hora() {
        assert_eq!(date_time(unix("2026-12-26T17:30:00Z"), 2026, &brt()).as_deref(), Some("sáb, 26/12 às 14:30"));
        assert_eq!(date_time(unix("2027-01-02T17:05:00Z"), 2026, &brt()).as_deref(), Some("sáb, 02/01/2027 às 14:05"));
        // vira o dia (e o ano) por causa do fuso
        assert_eq!(date_time(unix("2027-01-01T01:00:00Z"), 2026, &brt()).as_deref(), Some("qui, 31/12 às 22:00"));
    }

    #[test]
    fn estreia() {
        assert_eq!(premiere(Some(2027), Some(1), Some(12)).as_deref(), Some("12/01/2027"));
        assert_eq!(premiere(Some(2027), Some(1), None).as_deref(), Some("01/2027"));
        assert_eq!(premiere(Some(2027), None, None).as_deref(), Some("2027"));
        assert_eq!(premiere(None, Some(1), Some(12)), None);
        assert_eq!(premiere(None, None, None), None);
    }

    #[test]
    fn data_do_episodio() {
        assert_eq!(day(unix("2027-01-01T01:00:00Z"), &brt()).as_deref(), Some("31/12/2026"));
        assert_eq!(air_date("2016-04-04T13:30:00Z", &brt()).as_deref(), Some("04/04/2016"));
        assert_eq!(air_date("2016-04-04T01:30:00Z", &brt()).as_deref(), Some("03/04/2016"));
        assert_eq!(air_date("", &brt()), None);
        assert_eq!(air_date("em breve", &brt()), None);
    }
}
