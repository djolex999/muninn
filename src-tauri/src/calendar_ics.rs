//! Calendar events from an ICS feed (RFC 5545), the Windows replacement for EventKit: the user
//! pastes the calendar's secret ICS address and `events_between` gives the same `CalEvent`
//! values the Mac side builds. Pure: no network, no clock, no keychain (those live in
//! `calendar_windows.rs`), so every test here runs on the Mac too.
//!
//! What it understands: line unfolding (also a fold inside a multi-byte character), VEVENT with
//! nested VALARMs ignored, TZID (IANA names, Windows names such as "Central Europe Standard
//! Time", unknown names fall back to the machine's local zone), UTC, floating and all-day times,
//! RRULE/RDATE/EXDATE (the `rrule` crate does the expansion), moved or cancelled instances by
//! RECURRENCE-ID, STATUS:CANCELLED.
//!
//! What it does not: RECURRENCE-ID with RANGE=THISANDFUTURE (treated as one instance), EXRULE,
//! VTIMEZONE definitions (the TZID name is looked up, the block is not read).
#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::HashSet;
use std::str::FromStr;

use chrono::{DateTime, Days, Duration, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use rrule::{RRule, RRuleSet, Tz as RTz, Unvalidated};

use crate::detect::CalEvent;
use crate::error::AppError;

fn cal_err(message: impl Into<String>) -> AppError {
    AppError::Calendar {
        message: message.into(),
    }
}

/// Most instances of one recurring event returned for one query (an hourly rule over a day is 24).
const MAX_INSTANCES: u16 = 1000;

// ---------- the feed address ----------

/// The address as the user pasted it, ready to fetch: `webcal://` becomes `https://`, anything
/// but https is refused. The address is a secret (it is the only credential of the feed), so no
/// message here repeats it.
pub fn normalize_feed_url(raw: &str) -> Result<reqwest::Url, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(cal_err("Paste the calendar's secret ICS address first."));
    }
    let lower = trimmed.to_ascii_lowercase();
    let rewritten = if lower.starts_with("webcals://") {
        format!("https://{}", &trimmed["webcals://".len()..])
    } else if lower.starts_with("webcal://") {
        format!("https://{}", &trimmed["webcal://".len()..])
    } else {
        trimmed.to_owned()
    };
    let url = reqwest::Url::parse(&rewritten)
        .map_err(|_| cal_err("That is not a web address. Copy the whole ICS address (it starts with https)."))?;
    if url.scheme() != "https" {
        return Err(cal_err("Only https:// addresses are accepted (webcal:// is turned into https://)."));
    }
    if url.host_str().is_none_or(str::is_empty) {
        return Err(cal_err("That address has no host name. Copy the whole ICS address."));
    }
    Ok(url)
}

// ---------- content lines ----------

#[derive(Debug, Clone)]
struct Prop {
    /// Upper case.
    name: String,
    /// Keys upper case, values unquoted.
    params: Vec<(String, String)>,
    value: String,
}

impl Prop {
    fn param(&self, key: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

/// RFC 5545 unfolding on the bytes (a fold may split a multi-byte character), then lossy UTF-8.
fn unfold(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\r'
            && bytes.get(i + 1) == Some(&b'\n')
            && matches!(bytes.get(i + 2), Some(b' ' | b'\t'))
        {
            i += 3;
        } else if bytes[i] == b'\n' && matches!(bytes.get(i + 1), Some(b' ' | b'\t')) {
            i += 2;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Splits on `sep` outside double quotes.
fn split_unquoted(s: &str, sep: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_quotes = false;
    let mut from = 0;
    for (i, c) in s.char_indices() {
        if c == '"' {
            in_quotes = !in_quotes;
        } else if c == sep && !in_quotes {
            parts.push(&s[from..i]);
            from = i + c.len_utf8();
        }
    }
    parts.push(&s[from..]);
    parts
}

fn parse_line(line: &str) -> Option<Prop> {
    let mut in_quotes = false;
    let mut colon = None;
    for (i, c) in line.char_indices() {
        if c == '"' {
            in_quotes = !in_quotes;
        } else if c == ':' && !in_quotes {
            colon = Some(i);
            break;
        }
    }
    let colon = colon?;
    let (head, value) = (&line[..colon], &line[colon + 1..]);
    let mut parts = split_unquoted(head, ';').into_iter();
    let name = parts.next()?.trim().to_ascii_uppercase();
    if name.is_empty() {
        return None;
    }
    let params = parts
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((k.trim().to_ascii_uppercase(), v.trim().trim_matches('"').to_owned()))
        })
        .collect();
    Some(Prop {
        name,
        params,
        value: value.to_owned(),
    })
}

/// TEXT values: `\n` `\N` newline, `\,` `\;` `\\` the character itself.
fn unescape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

// ---------- time zones ----------

/// Windows (CLDR "001") zone names, which Outlook and Exchange write as TZID, to IANA names.
/// A test checks that every right-hand side is a name chrono-tz knows.
const WINDOWS_ZONES: &[(&str, &str)] = &[
    ("Dateline Standard Time", "Etc/GMT+12"),
    ("UTC-11", "Etc/GMT+11"),
    ("Aleutian Standard Time", "America/Adak"),
    ("Hawaiian Standard Time", "Pacific/Honolulu"),
    ("Marquesas Standard Time", "Pacific/Marquesas"),
    ("Alaskan Standard Time", "America/Anchorage"),
    ("UTC-09", "Etc/GMT+9"),
    ("Pacific Standard Time (Mexico)", "America/Tijuana"),
    ("UTC-08", "Etc/GMT+8"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("US Mountain Standard Time", "America/Phoenix"),
    ("Mountain Standard Time (Mexico)", "America/Mazatlan"),
    ("Mountain Standard Time", "America/Denver"),
    ("Yukon Standard Time", "America/Whitehorse"),
    ("Central America Standard Time", "America/Guatemala"),
    ("Central Standard Time", "America/Chicago"),
    ("Easter Island Standard Time", "Pacific/Easter"),
    ("Central Standard Time (Mexico)", "America/Mexico_City"),
    ("Canada Central Standard Time", "America/Regina"),
    ("SA Pacific Standard Time", "America/Bogota"),
    ("Eastern Standard Time (Mexico)", "America/Cancun"),
    ("Eastern Standard Time", "America/New_York"),
    ("Haiti Standard Time", "America/Port-au-Prince"),
    ("Cuba Standard Time", "America/Havana"),
    ("US Eastern Standard Time", "America/Indiana/Indianapolis"),
    ("Turks And Caicos Standard Time", "America/Grand_Turk"),
    ("Paraguay Standard Time", "America/Asuncion"),
    ("Atlantic Standard Time", "America/Halifax"),
    ("Venezuela Standard Time", "America/Caracas"),
    ("Central Brazilian Standard Time", "America/Cuiaba"),
    ("SA Western Standard Time", "America/La_Paz"),
    ("Pacific SA Standard Time", "America/Santiago"),
    ("Newfoundland Standard Time", "America/St_Johns"),
    ("Tocantins Standard Time", "America/Araguaina"),
    ("E. South America Standard Time", "America/Sao_Paulo"),
    ("SA Eastern Standard Time", "America/Cayenne"),
    ("Argentina Standard Time", "America/Argentina/Buenos_Aires"),
    ("Greenland Standard Time", "America/Nuuk"),
    ("Montevideo Standard Time", "America/Montevideo"),
    ("Magallanes Standard Time", "America/Punta_Arenas"),
    ("Saint Pierre Standard Time", "America/Miquelon"),
    ("Bahia Standard Time", "America/Bahia"),
    ("UTC-02", "Etc/GMT+2"),
    ("Azores Standard Time", "Atlantic/Azores"),
    ("Cape Verde Standard Time", "Atlantic/Cape_Verde"),
    ("UTC", "Etc/UTC"),
    ("GMT Standard Time", "Europe/London"),
    ("Greenwich Standard Time", "Atlantic/Reykjavik"),
    ("Sao Tome Standard Time", "Africa/Sao_Tome"),
    ("Morocco Standard Time", "Africa/Casablanca"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("Central Europe Standard Time", "Europe/Budapest"),
    ("Romance Standard Time", "Europe/Paris"),
    ("Central European Standard Time", "Europe/Warsaw"),
    ("W. Central Africa Standard Time", "Africa/Lagos"),
    ("GTB Standard Time", "Europe/Bucharest"),
    ("Middle East Standard Time", "Asia/Beirut"),
    ("Egypt Standard Time", "Africa/Cairo"),
    ("E. Europe Standard Time", "Europe/Chisinau"),
    ("West Bank Standard Time", "Asia/Hebron"),
    ("South Africa Standard Time", "Africa/Johannesburg"),
    ("FLE Standard Time", "Europe/Kyiv"),
    ("Israel Standard Time", "Asia/Jerusalem"),
    ("South Sudan Standard Time", "Africa/Juba"),
    ("Kaliningrad Standard Time", "Europe/Kaliningrad"),
    ("Sudan Standard Time", "Africa/Khartoum"),
    ("Libya Standard Time", "Africa/Tripoli"),
    ("Namibia Standard Time", "Africa/Windhoek"),
    ("Jordan Standard Time", "Asia/Amman"),
    ("Arabic Standard Time", "Asia/Baghdad"),
    ("Syria Standard Time", "Asia/Damascus"),
    ("Turkey Standard Time", "Europe/Istanbul"),
    ("Arab Standard Time", "Asia/Riyadh"),
    ("Belarus Standard Time", "Europe/Minsk"),
    ("Russian Standard Time", "Europe/Moscow"),
    ("E. Africa Standard Time", "Africa/Nairobi"),
    ("Volgograd Standard Time", "Europe/Volgograd"),
    ("Iran Standard Time", "Asia/Tehran"),
    ("Arabian Standard Time", "Asia/Dubai"),
    ("Astrakhan Standard Time", "Europe/Astrakhan"),
    ("Azerbaijan Standard Time", "Asia/Baku"),
    ("Russia Time Zone 3", "Europe/Samara"),
    ("Mauritius Standard Time", "Indian/Mauritius"),
    ("Saratov Standard Time", "Europe/Saratov"),
    ("Georgian Standard Time", "Asia/Tbilisi"),
    ("Caucasus Standard Time", "Asia/Yerevan"),
    ("Afghanistan Standard Time", "Asia/Kabul"),
    ("West Asia Standard Time", "Asia/Tashkent"),
    ("Ekaterinburg Standard Time", "Asia/Yekaterinburg"),
    ("Pakistan Standard Time", "Asia/Karachi"),
    ("Qyzylorda Standard Time", "Asia/Qyzylorda"),
    ("India Standard Time", "Asia/Kolkata"),
    ("Sri Lanka Standard Time", "Asia/Colombo"),
    ("Nepal Standard Time", "Asia/Kathmandu"),
    ("Central Asia Standard Time", "Asia/Almaty"),
    ("Bangladesh Standard Time", "Asia/Dhaka"),
    ("Omsk Standard Time", "Asia/Omsk"),
    ("Myanmar Standard Time", "Asia/Yangon"),
    ("SE Asia Standard Time", "Asia/Bangkok"),
    ("Altai Standard Time", "Asia/Barnaul"),
    ("W. Mongolia Standard Time", "Asia/Hovd"),
    ("North Asia Standard Time", "Asia/Krasnoyarsk"),
    ("N. Central Asia Standard Time", "Asia/Novosibirsk"),
    ("Tomsk Standard Time", "Asia/Tomsk"),
    ("China Standard Time", "Asia/Shanghai"),
    ("North Asia East Standard Time", "Asia/Irkutsk"),
    ("Singapore Standard Time", "Asia/Singapore"),
    ("W. Australia Standard Time", "Australia/Perth"),
    ("Taipei Standard Time", "Asia/Taipei"),
    ("Ulaanbaatar Standard Time", "Asia/Ulaanbaatar"),
    ("Aus Central W. Standard Time", "Australia/Eucla"),
    ("Transbaikal Standard Time", "Asia/Chita"),
    ("Tokyo Standard Time", "Asia/Tokyo"),
    ("North Korea Standard Time", "Asia/Pyongyang"),
    ("Korea Standard Time", "Asia/Seoul"),
    ("Yakutsk Standard Time", "Asia/Yakutsk"),
    ("Cen. Australia Standard Time", "Australia/Adelaide"),
    ("AUS Central Standard Time", "Australia/Darwin"),
    ("E. Australia Standard Time", "Australia/Brisbane"),
    ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("West Pacific Standard Time", "Pacific/Port_Moresby"),
    ("Tasmania Standard Time", "Australia/Hobart"),
    ("Vladivostok Standard Time", "Asia/Vladivostok"),
    ("Lord Howe Standard Time", "Australia/Lord_Howe"),
    ("Bougainville Standard Time", "Pacific/Bougainville"),
    ("Russia Time Zone 10", "Asia/Srednekolymsk"),
    ("Magadan Standard Time", "Asia/Magadan"),
    ("Norfolk Standard Time", "Pacific/Norfolk"),
    ("Sakhalin Standard Time", "Asia/Sakhalin"),
    ("Central Pacific Standard Time", "Pacific/Guadalcanal"),
    ("Russia Time Zone 11", "Asia/Kamchatka"),
    ("New Zealand Standard Time", "Pacific/Auckland"),
    ("UTC+12", "Etc/GMT-12"),
    ("Fiji Standard Time", "Pacific/Fiji"),
    ("Kamchatka Standard Time", "Asia/Kamchatka"),
    ("Chatham Islands Standard Time", "Pacific/Chatham"),
    ("UTC+13", "Etc/GMT-13"),
    ("Tonga Standard Time", "Pacific/Tongatapu"),
    ("Samoa Standard Time", "Pacific/Apia"),
    ("Line Islands Standard Time", "Pacific/Kiritimati"),
];

/// A TZID value as a zone: an IANA name, a Windows name, an IANA name in a different case, or an
/// IANA name behind a prefix (`/mozilla.org/20050126_1/Europe/Belgrade`). `None` when unknown.
fn resolve_tz(raw: &str) -> Option<chrono_tz::Tz> {
    let name = raw.trim().trim_matches('"');
    if name.is_empty() {
        return None;
    }
    if let Ok(tz) = name.parse::<chrono_tz::Tz>() {
        return Some(tz);
    }
    if let Some((_, iana)) = WINDOWS_ZONES.iter().find(|(win, _)| win.eq_ignore_ascii_case(name)) {
        return iana.parse::<chrono_tz::Tz>().ok();
    }
    if let Some(tz) = chrono_tz::TZ_VARIANTS.iter().find(|tz| tz.name().eq_ignore_ascii_case(name)) {
        return Some(*tz);
    }
    let parts: Vec<&str> = name.split('/').filter(|p| !p.is_empty()).collect();
    (1..parts.len()).find_map(|i| parts[i..].join("/").parse::<chrono_tz::Tz>().ok())
}

// ---------- points in time ----------

/// A DTSTART, DTEND, RECURRENCE-ID, RDATE or EXDATE value as the feed gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moment {
    /// `VALUE=DATE`: a whole day in the machine's zone.
    Date(NaiveDate),
    /// No zone and no `Z`: the machine's zone.
    Floating(NaiveDateTime),
    Zoned(NaiveDateTime, chrono_tz::Tz),
    Utc(NaiveDateTime),
}

impl Moment {
    /// The same kind of time (same zone) at another wall-clock reading.
    fn with_naive(self, naive: NaiveDateTime) -> Self {
        match self {
            Self::Date(_) | Self::Floating(_) => Self::Floating(naive),
            Self::Zoned(_, tz) => Self::Zoned(naive, tz),
            Self::Utc(_) => Self::Utc(naive),
        }
    }

    /// As the rrule crate's date-time. `None` for a reading that does not exist (a local time in
    /// a spring-forward gap is moved an hour on first).
    fn to_dt(self) -> Option<DateTime<RTz>> {
        match self {
            Self::Date(d) => RTz::LOCAL.from_local_datetime(&d.and_time(NaiveTime::MIN)).earliest(),
            Self::Floating(n) => RTz::LOCAL.from_local_datetime(&n).earliest(),
            Self::Zoned(n, tz) => {
                let zone = RTz::Tz(tz);
                zone.from_local_datetime(&n)
                    .earliest()
                    .or_else(|| zone.from_local_datetime(&(n + Duration::hours(1))).earliest())
            }
            Self::Utc(n) => Some(RTz::UTC.from_utc_datetime(&n)),
        }
    }

    fn ts(self) -> Option<i64> {
        self.to_dt().map(|d| d.timestamp())
    }
}

fn parse_moment(value: &str, tzid: Option<&str>, is_date: bool) -> Option<Moment> {
    let v = value.trim();
    if is_date || (v.len() == 8 && v.bytes().all(|b| b.is_ascii_digit())) {
        return NaiveDate::parse_from_str(v, "%Y%m%d").ok().map(Moment::Date);
    }
    let (body, zulu) = match v.strip_suffix(['Z', 'z']) {
        Some(b) => (b, true),
        None => (v, false),
    };
    let naive = NaiveDateTime::parse_from_str(body, "%Y%m%dT%H%M%S").ok()?;
    if zulu {
        return Some(Moment::Utc(naive));
    }
    Some(match tzid.and_then(resolve_tz) {
        Some(tz) => Moment::Zoned(naive, tz),
        None => Moment::Floating(naive),
    })
}

/// Every time in a (possibly comma separated) date property. A PERIOD keeps only its start.
fn parse_moments(prop: &Prop) -> Vec<Moment> {
    let is_date = prop.param("VALUE") == Some("DATE");
    prop.value
        .split(',')
        .filter_map(|item| parse_moment(item.split('/').next().unwrap_or(item), prop.param("TZID"), is_date))
        .collect()
}

/// `P1DT2H30M`, `-PT15M`, `P2W` as seconds.
fn parse_duration(v: &str) -> Option<i64> {
    let v = v.trim();
    let (negative, rest) = match v.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, v.strip_prefix('+').unwrap_or(v)),
    };
    let rest = rest.strip_prefix('P')?;
    let mut total = 0i64;
    let mut digits = String::new();
    let mut in_time = false;
    for c in rest.chars() {
        let unit = match (c, in_time) {
            ('0'..='9', _) => {
                digits.push(c);
                continue;
            }
            ('T', _) => {
                in_time = true;
                continue;
            }
            ('W', _) => 604_800,
            ('D', _) => 86_400,
            ('H', true) => 3_600,
            ('M', true) => 60,
            ('S', true) => 1,
            _ => return None,
        };
        total += digits.parse::<i64>().ok()? * unit;
        digits.clear();
    }
    if !digits.is_empty() {
        return None;
    }
    Some(if negative { -total } else { total })
}

// ---------- events ----------

#[derive(Debug, Clone, Copy)]
enum Span {
    /// All-day: this many days (at least 1).
    Days(i64),
    Secs(i64),
}

#[derive(Debug, Clone)]
struct Attendee {
    name: String,
    /// Lower case, without `mailto:`.
    address: String,
}

#[derive(Debug, Clone)]
struct IcsEvent {
    uid: String,
    title: String,
    location: Option<String>,
    url: Option<String>,
    notes: Option<String>,
    start: Moment,
    span: Span,
    /// RRULE values with UNTIL rewritten to UTC (the rrule crate insists on it).
    rrules: Vec<String>,
    rdates: Vec<Moment>,
    exdates: Vec<Moment>,
    recurrence_id: Option<Moment>,
    cancelled: bool,
    attendees: Vec<Attendee>,
}

/// A parsed feed. Cheap to keep: the instances of recurring events are made per query.
#[derive(Debug, Clone, Default)]
pub struct IcsFeed {
    events: Vec<IcsEvent>,
    /// Google names the primary calendar after its owner's address (`X-WR-CALNAME`): that
    /// address is the user, and is left out of the attendees like EventKit's `isCurrentUser`.
    /// Other feeds do not say who the user is, and then every attendee stays.
    self_address: Option<String>,
}

impl IcsFeed {
    /// Events in the feed, instances of a series counted once. For the tests.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.events.len()
    }
}

const VIDEO_HOSTS: &[&str] = &[
    "meet.google.com",
    "zoom.us",
    "teams.microsoft.com",
    "teams.live.com",
    "webex.com",
    "whereby.com",
    "facetime.apple.com",
];

/// The first link to a video call in `text` (the hosts `detect::classify_event` knows).
fn find_meeting_link(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '(' | ')' | '[' | ']'))
        .filter(|w| w.starts_with("https://") || w.starts_with("http://"))
        .find(|w| {
            let lower = w.to_lowercase();
            VIDEO_HOSTS.iter().any(|h| lower.contains(h))
        })
        .map(|w| w.trim_end_matches(['.', ',', ';']).to_owned())
}

fn non_empty(s: String) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_owned())
}

/// UNTIL as a UTC instant, whatever the feed wrote: a date means the end of that day, a reading
/// without `Z` is in the event's own zone. The rrule crate rejects an UNTIL whose zone does not
/// match DTSTART's, and Outlook and Google do not agree on that.
fn normalize_rrule(rule: &str, start: Moment) -> String {
    split_unquoted(rule.trim(), ';')
        .into_iter()
        .map(|part| {
            let Some((key, value)) = part.split_once('=') else {
                return part.to_owned();
            };
            if !key.eq_ignore_ascii_case("UNTIL") {
                return part.to_owned();
            }
            let until = parse_moment(value, None, false).and_then(|m| match m {
                Moment::Utc(_) => m.to_dt(),
                Moment::Date(d) => start.with_naive(d.and_hms_opt(23, 59, 59)?).to_dt(),
                Moment::Floating(n) | Moment::Zoned(n, _) => start.with_naive(n).to_dt(),
            });
            match until {
                Some(dt) => format!("UNTIL={}", dt.with_timezone(&Utc).format("%Y%m%dT%H%M%SZ")),
                None => part.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn span_of(start: Moment, end: Option<Moment>, duration: Option<i64>) -> Option<Span> {
    if let Moment::Date(start_day) = start {
        let days = match (end, duration) {
            (Some(Moment::Date(end_day)), _) => (end_day - start_day).num_days(),
            (Some(other), _) => (other.ts()? - start.ts()? + 86_399) / 86_400,
            (None, Some(secs)) => (secs + 86_399) / 86_400,
            (None, None) => 1,
        };
        return Some(Span::Days(days.max(1)));
    }
    let secs = match (end, duration) {
        (Some(e), _) => e.ts()? - start.ts()?,
        (None, Some(secs)) => secs,
        (None, None) => 0,
    };
    Some(Span::Secs(secs.max(0)))
}

fn attendee_of(prop: &Prop) -> Option<Attendee> {
    // Rooms and equipment are listed as attendees by Google and Exchange: not people.
    if matches!(prop.param("CUTYPE"), Some(t) if t.eq_ignore_ascii_case("RESOURCE") || t.eq_ignore_ascii_case("ROOM")) {
        return None;
    }
    let value = prop.value.trim();
    let address = value
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("mailto:"))
        .map_or(value, |_| &value[7..])
        .trim()
        .to_lowercase();
    let name = match prop.param("CN").map(str::trim) {
        Some(cn) if !cn.is_empty() => cn.to_owned(),
        // Without a display name the part before the `@`: a whole address would come out of
        // `detect::clean_invited_name` as "ana petrovic example.com".
        _ => address.split('@').next().unwrap_or_default().to_owned(),
    };
    (!name.is_empty()).then_some(Attendee { name, address })
}

fn build_event(props: &[Prop]) -> Option<IcsEvent> {
    let first = |name: &str| props.iter().find(|p| p.name == name);
    let text = |name: &str| first(name).map(|p| unescape_text(&p.value));

    let start = parse_moments(first("DTSTART")?).into_iter().next()?;
    let end = first("DTEND").and_then(|p| parse_moments(p).into_iter().next());
    let duration = first("DURATION").and_then(|p| parse_duration(&p.value));
    let span = span_of(start, end, duration)?;

    let title = text("SUMMARY").and_then(non_empty).unwrap_or_else(|| "(No title)".to_owned());
    let location = text("LOCATION").and_then(non_empty);
    let notes = text("DESCRIPTION").and_then(non_empty);
    let url = first("URL")
        .map(|p| p.value.trim().to_owned())
        .or_else(|| first("X-GOOGLE-CONFERENCE").map(|p| p.value.trim().to_owned()))
        .or_else(|| first("X-MICROSOFT-SKYPETEAMSMEETINGURL").map(|p| p.value.trim().to_owned()))
        .filter(|u| !u.is_empty())
        .or_else(|| location.as_deref().and_then(find_meeting_link))
        .or_else(|| notes.as_deref().and_then(find_meeting_link));

    let mut attendees: Vec<Attendee> = Vec::new();
    for a in props.iter().filter(|p| p.name == "ATTENDEE").filter_map(attendee_of) {
        if !attendees.iter().any(|x| x.address == a.address && x.name == a.name) {
            attendees.push(a);
        }
    }

    Some(IcsEvent {
        uid: first("UID").map(|p| p.value.trim().to_owned()).filter(|u| !u.is_empty()).unwrap_or_else(|| title.clone()),
        title,
        location,
        url,
        notes,
        start,
        span,
        rrules: props
            .iter()
            .filter(|p| p.name == "RRULE")
            .map(|p| normalize_rrule(&p.value, start))
            .collect(),
        rdates: props.iter().filter(|p| p.name == "RDATE").flat_map(parse_moments).collect(),
        exdates: props.iter().filter(|p| p.name == "EXDATE").flat_map(parse_moments).collect(),
        recurrence_id: first("RECURRENCE-ID").and_then(|p| parse_moments(p).into_iter().next()),
        cancelled: first("STATUS").is_some_and(|p| p.value.trim().eq_ignore_ascii_case("CANCELLED")),
        attendees,
    })
}

/// Reads a feed. Events that cannot be understood (no start, a date that does not exist) are
/// left out one by one; text that is not an ICS file at all is an error, because that is what a
/// wrong address returns (an HTML page).
pub fn parse_feed(bytes: &[u8]) -> Result<IcsFeed, AppError> {
    let text = unfold(bytes);
    let mut saw_calendar = false;
    let mut feed = IcsFeed::default();
    let mut current: Option<Vec<Prop>> = None;
    let mut nested = 0u32;
    for line in text.lines() {
        let Some(prop) = parse_line(line) else { continue };
        match prop.name.as_str() {
            "BEGIN" => {
                let kind = prop.value.trim().to_ascii_uppercase();
                if kind == "VCALENDAR" {
                    saw_calendar = true;
                } else if current.is_some() {
                    nested += 1;
                } else if kind == "VEVENT" {
                    current = Some(Vec::new());
                    nested = 0;
                }
            }
            "END" => {
                if nested > 0 {
                    nested -= 1;
                } else if prop.value.trim().eq_ignore_ascii_case("VEVENT") {
                    if let Some(event) = current.take().and_then(|props| build_event(&props)) {
                        feed.events.push(event);
                    }
                }
            }
            "X-WR-CALNAME" if current.is_none() => {
                let name = prop.value.trim();
                if name.contains('@') && !name.contains(char::is_whitespace) {
                    feed.self_address = Some(name.to_lowercase());
                }
            }
            _ => {
                // A VALARM's DESCRIPTION and TRIGGER are not the event's.
                if nested == 0 {
                    if let Some(props) = current.as_mut() {
                        props.push(prop);
                    }
                }
            }
        }
    }
    if !saw_calendar {
        return Err(cal_err(
            "That address did not return a calendar (an ICS file starts with BEGIN:VCALENDAR). \
             Copy the ICS address itself, not the page that shows it.",
        ));
    }
    Ok(feed)
}

// ---------- expansion ----------

/// Starts of the instances of `ev` that can overlap `[from_ts, to_ts]`, ascending, no repeats.
fn instance_starts(ev: &IcsEvent, from_ts: i64, to_ts: i64) -> Vec<DateTime<RTz>> {
    let Some(dt_start) = ev.start.to_dt() else {
        return Vec::new();
    };
    let longest = match ev.span {
        Span::Days(d) => d * 86_400 + 3_600,
        Span::Secs(s) => s,
    };
    let mut starts: Vec<DateTime<RTz>> = Vec::new();

    let mut set = RRuleSet::new(dt_start);
    for rule in &ev.rrules {
        if let Ok(valid) = RRule::<Unvalidated>::from_str(rule).and_then(|r| r.validate(dt_start)) {
            set = set.rrule(valid);
        }
    }
    let exdates: HashSet<i64> = ev.exdates.iter().filter_map(|m| m.ts()).collect();
    let extra = ev.rdates.iter().filter_map(|m| m.to_dt());

    if set.get_rrule().is_empty() {
        // One event (or a rule that could not be read: show it once rather than not at all).
        starts.push(dt_start);
        starts.extend(extra);
    } else {
        // DTSTART is always the first instance, even when the rule would not produce it. A repeat
        // is possible (rrule emits an RDATE equal to a rule date twice) and is dropped below.
        set = set.rdate(dt_start);
        for rdate in extra {
            set = set.rdate(rdate);
        }
        let after = RTz::UTC.timestamp_opt(from_ts.saturating_sub(longest).saturating_sub(1), 0).single();
        let before = RTz::UTC.timestamp_opt(to_ts, 0).single();
        if let (Some(after), Some(before)) = (after, before) {
            starts = set.after(after).before(before).all(MAX_INSTANCES).dates;
        }
    }

    starts.retain(|d| !exdates.contains(&d.timestamp()));
    starts.sort_by_key(DateTime::timestamp);
    starts.dedup_by_key(|d| d.timestamp());
    starts
}

fn instance(ev: &IcsEvent, start: DateTime<RTz>, attendees: &[String]) -> CalEvent {
    let start_ts = start.timestamp();
    let (end_ts, all_day) = match ev.span {
        Span::Secs(secs) => (start_ts + secs, false),
        Span::Days(days) => {
            // EventKit ends an all-day event at the last second of its last day.
            let next_midnight = u64::try_from(days)
                .ok()
                .and_then(|d| start.naive_local().date().checked_add_days(Days::new(d)))
                .and_then(|day| RTz::LOCAL.from_local_datetime(&day.and_time(NaiveTime::MIN)).earliest())
                .map_or(start_ts + days * 86_400, |d| d.timestamp());
            (next_midnight - 1, true)
        }
    };
    CalEvent {
        id: format!("{}@{start_ts}", ev.uid),
        title: ev.title.clone(),
        start_ts,
        end_ts,
        location: ev.location.clone(),
        url: ev.url.clone(),
        notes: ev.notes.clone(),
        all_day,
        attendees: attendees.to_vec(),
    }
}

/// Events overlapping `[from_ts, to_ts]` (unix seconds), cancelled ones skipped, in start order.
/// The same contract as the EventKit `fetch_events`.
pub fn events_between(feed: &IcsFeed, from_ts: i64, to_ts: i64) -> Vec<CalEvent> {
    // Instances that were moved or cancelled: the series must not also show them where they were.
    let replaced: HashSet<(&str, i64)> = feed
        .events
        .iter()
        .filter_map(|e| Some((e.uid.as_str(), e.recurrence_id?.ts()?)))
        .collect();

    let mut out: Vec<CalEvent> = Vec::new();
    for ev in feed.events.iter().filter(|e| !e.cancelled) {
        let attendees: Vec<String> = ev
            .attendees
            .iter()
            .filter(|a| feed.self_address.as_deref() != Some(a.address.as_str()))
            .map(|a| a.name.clone())
            .fold(Vec::new(), |mut names, n| {
                if !names.contains(&n) {
                    names.push(n);
                }
                names
            });
        let starts = if ev.recurrence_id.is_some() {
            ev.start.to_dt().into_iter().collect()
        } else if ev.start.ts().is_some_and(|s| s > to_ts) {
            Vec::new()
        } else {
            instance_starts(ev, from_ts, to_ts)
        };
        for start in starts {
            if ev.recurrence_id.is_none() && replaced.contains(&(ev.uid.as_str(), start.timestamp())) {
                continue;
            }
            let item = instance(ev, start, &attendees);
            // A zero-length event counts at its start.
            if item.start_ts <= to_ts && item.end_ts.max(item.start_ts + 1) > from_ts {
                out.push(item);
            }
        }
    }
    out.sort_by(|a, b| a.start_ts.cmp(&b.start_ts).then_with(|| a.id.cmp(&b.id)));
    out.dedup_by(|a, b| a.id == b.id);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Local;

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().timestamp()
    }

    fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().timestamp()
    }

    /// Fixtures are written with `\n` and a leading-space fold; feeds use CRLF.
    fn crlf(body: &str) -> String {
        body.replace('\n', "\r\n")
    }

    fn feed_text(body: &str) -> String {
        crlf(&format!("BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//test//EN\n{body}END:VCALENDAR\n"))
    }

    fn parsed(body: &str) -> IcsFeed {
        parse_feed(feed_text(body).as_bytes()).expect("fixture parses")
    }

    fn between(body: &str, from: i64, to: i64) -> Vec<CalEvent> {
        events_between(&parsed(body), from, to)
    }

    /// A wide window around December 2026 (and the months either side).
    fn wide(body: &str) -> Vec<CalEvent> {
        between(body, utc(2026, 11, 1, 0, 0), utc(2027, 4, 30, 0, 0))
    }

    const GOOGLE: &str = "\
X-WR-CALNAME:djole@example.com
X-WR-TIMEZONE:Europe/Belgrade
BEGIN:VEVENT
DTSTART:20261201T090000Z
DTEND:20261201T093000Z
DTSTAMP:20261120T101500Z
UID:abc123def@google.com
ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=ACCEPTED;CN=Djole;X-NUM-GUESTS=0:mailto:djole@example.com
ATTENDEE;CUTYPE=INDIVIDUAL;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;CN=Ana Petrovic;X-NUM-GUESTS=0:mailto:ana@example.com
ATTENDEE;CUTYPE=RESOURCE;ROLE=NON-PARTICIPANT;PARTSTAT=ACCEPTED;CN=Room 4:mailto:room4@resource.calendar.google.com
ATTENDEE;CUTYPE=INDIVIDUAL;PARTSTAT=NEEDS-ACTION:mailto:marko.jovanovic@example.com
DESCRIPTION:Plan Q1\\, budget\\; hiring\\nJoin with Google Meet: https://meet.google.com/abc-defg-hij\\nMore info at https://example.com
LOCATION:
ORGANIZER;CN=Ana Petrovic:mailto:ana@example.com
SEQUENCE:0
STATUS:CONFIRMED
SUMMARY:Planning\\, Q1
TRANSP:OPAQUE
X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij
END:VEVENT
";

    #[test]
    fn google_style_event_has_all_fields() {
        let events = wide(GOOGLE);
        assert_eq!(events.len(), 1);
        let e = &events[0];
        assert_eq!(e.id, format!("abc123def@google.com@{}", utc(2026, 12, 1, 9, 0)));
        assert_eq!(e.title, "Planning, Q1");
        assert_eq!((e.start_ts, e.end_ts), (utc(2026, 12, 1, 9, 0), utc(2026, 12, 1, 9, 30)));
        assert!(!e.all_day);
        assert_eq!(e.location, None, "an empty LOCATION is no location");
        assert_eq!(e.url.as_deref(), Some("https://meet.google.com/abc-defg-hij"));
        assert_eq!(e.notes.as_deref(), Some("Plan Q1, budget; hiring\nJoin with Google Meet: https://meet.google.com/abc-defg-hij\nMore info at https://example.com"));
        // The user (X-WR-CALNAME) and the room are left out; a guest without a name keeps the
        // part of the address before the @.
        assert_eq!(e.attendees, vec!["Ana Petrovic", "marko.jovanovic"]);
        assert_eq!(crate::detect::classify_event(e), crate::detect::EventClass::Online);
    }

    const OUTLOOK: &str = "\
METHOD:PUBLISH
X-WR-CALNAME:Calendar
BEGIN:VTIMEZONE
TZID:W. Europe Standard Time
BEGIN:STANDARD
DTSTART:16011028T030000
RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=10
TZOFFSETFROM:+0200
TZOFFSETTO:+0100
END:STANDARD
BEGIN:DAYLIGHT
DTSTART:16010325T020000
RRULE:FREQ=YEARLY;BYDAY=-1SU;BYMONTH=3
TZOFFSETFROM:+0100
TZOFFSETTO:+0200
END:DAYLIGHT
END:VTIMEZONE
BEGIN:VEVENT
UID:040000008200E00074C5B7101A82E00800000000
SUMMARY:Sync with the team
DTSTART;TZID=W. Europe Standard Time:20261201T100000
DTEND;TZID=W. Europe Standard Time:20261201T110000
LOCATION:Microsoft Teams Meeting
DESCRIPTION:Microsoft Teams meeting\\nJoin: <https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0>\\n
ORGANIZER;CN=\"Petrovic, Ana\":mailto:ana@contoso.com
ATTENDEE;CN=\"Petrovic, Ana\";ROLE=REQ-PARTICIPANT;PARTSTAT=ACCEPTED:mailto:ana@contoso.com
ATTENDEE;CN=Djole Markovic;ROLE=REQ-PARTICIPANT;PARTSTAT=TENTATIVE:mailto:djole@contoso.com
BEGIN:VALARM
TRIGGER:-PT15M
ACTION:DISPLAY
DESCRIPTION:Reminder
END:VALARM
END:VEVENT
BEGIN:VEVENT
UID:summer-1
SUMMARY:Summer sync
DTSTART;TZID=W. Europe Standard Time:20270701T100000
DTEND;TZID=W. Europe Standard Time:20270701T103000
END:VEVENT
";

    #[test]
    fn outlook_style_feed_uses_windows_zone_names() {
        let events = wide(OUTLOOK);
        assert_eq!(events.len(), 1, "July 2027 is outside the window");
        let e = &events[0];
        // 10:00 in Central Europe in December is UTC+1.
        assert_eq!((e.start_ts, e.end_ts), (utc(2026, 12, 1, 9, 0), utc(2026, 12, 1, 10, 0)));
        assert_eq!(e.title, "Sync with the team");
        assert_eq!(e.location.as_deref(), Some("Microsoft Teams Meeting"));
        assert_eq!(
            e.url.as_deref(),
            Some("https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0"),
            "the Teams link in the body, brackets removed"
        );
        // The VALARM's DESCRIPTION is not the event's; a quoted CN with a comma stays whole.
        assert!(e.notes.as_deref().is_some_and(|n| n.starts_with("Microsoft Teams meeting")));
        // Outlook does not say who the user is: everyone stays.
        assert_eq!(e.attendees, vec!["Petrovic, Ana", "Djole Markovic"]);
        // Summer: UTC+2.
        let july = between(OUTLOOK, utc(2027, 6, 30, 0, 0), utc(2027, 7, 2, 0, 0));
        assert_eq!(july[0].start_ts, utc(2027, 7, 1, 8, 0));
    }

    #[test]
    fn iana_tzid_and_zone_name_variants() {
        let body = "\
BEGIN:VEVENT
UID:ny
DTSTART;TZID=America/New_York:20261201T090000
DTEND;TZID=America/New_York:20261201T100000
SUMMARY:New York
END:VEVENT
BEGIN:VEVENT
UID:prefixed
DTSTART;TZID=/mozilla.org/20050126_1/Europe/Belgrade:20261201T100000
DTEND;TZID=/mozilla.org/20050126_1/Europe/Belgrade:20261201T110000
SUMMARY:Prefixed
END:VEVENT
BEGIN:VEVENT
UID:lower
DTSTART;TZID=europe/belgrade:20261202T100000
SUMMARY:Lower case
END:VEVENT
";
        let events = wide(body);
        let by = |t: &str| events.iter().find(|e| e.title == t).unwrap().start_ts;
        assert_eq!(by("New York"), utc(2026, 12, 1, 14, 0));
        assert_eq!(by("Prefixed"), utc(2026, 12, 1, 9, 0));
        assert_eq!(by("Lower case"), utc(2026, 12, 2, 9, 0));
    }

    #[test]
    fn every_windows_zone_maps_to_a_known_zone() {
        for (win, iana) in WINDOWS_ZONES {
            assert!(iana.parse::<chrono_tz::Tz>().is_ok(), "{win} -> {iana} is not a zone chrono-tz knows");
            assert!(resolve_tz(win).is_some(), "{win} does not resolve");
        }
    }

    #[test]
    fn unknown_tzid_and_floating_times_use_the_local_zone() {
        let body = "\
BEGIN:VEVENT
UID:unknown
DTSTART;TZID=Customized Time Zone:20261201T090000
DTEND;TZID=Customized Time Zone:20261201T100000
SUMMARY:Unknown zone
END:VEVENT
BEGIN:VEVENT
UID:floating
DTSTART:20261202T090000
DTEND:20261202T100000
SUMMARY:Floating
END:VEVENT
";
        let events = wide(body);
        assert_eq!(events[0].start_ts, local(2026, 12, 1, 9, 0));
        assert_eq!(events[1].start_ts, local(2026, 12, 2, 9, 0));
        assert_eq!(events[1].end_ts, local(2026, 12, 2, 10, 0));
    }

    #[test]
    fn all_day_events_span_whole_local_days() {
        let body = "\
BEGIN:VEVENT
UID:holiday
DTSTART;VALUE=DATE:20261208
DTEND;VALUE=DATE:20261209
SUMMARY:Holiday
END:VEVENT
BEGIN:VEVENT
UID:trip
DTSTART;VALUE=DATE:20261215
DTEND;VALUE=DATE:20261218
SUMMARY:Trip
END:VEVENT
BEGIN:VEVENT
UID:nodtend
DTSTART;VALUE=DATE:20261220
SUMMARY:No end
END:VEVENT
";
        let events = wide(body);
        assert_eq!(events.len(), 3);
        assert!(events.iter().all(|e| e.all_day));
        assert_eq!(events[0].start_ts, local(2026, 12, 8, 0, 0));
        assert_eq!(events[0].end_ts, local(2026, 12, 9, 0, 0) - 1);
        assert_eq!(events[1].end_ts, local(2026, 12, 18, 0, 0) - 1, "three days");
        assert_eq!(events[2].end_ts, local(2026, 12, 21, 0, 0) - 1, "one day when DTEND is missing");
        assert_eq!(crate::detect::classify_event(&events[0]), crate::detect::EventClass::Ignore);
    }

    const WEEKLY: &str = "\
BEGIN:VEVENT
UID:weekly@x
SUMMARY:Weekly sync
DTSTART;TZID=Europe/Belgrade:20261103T100000
DTEND;TZID=Europe/Belgrade:20261103T110000
RRULE:FREQ=WEEKLY;BYDAY=TU;UNTIL=20261231T225959Z
EXDATE;TZID=Europe/Belgrade:20261117T100000
END:VEVENT
BEGIN:VEVENT
UID:weekly@x
SUMMARY:Weekly sync (moved)
RECURRENCE-ID;TZID=Europe/Belgrade:20261124T100000
DTSTART;TZID=Europe/Belgrade:20261125T110000
DTEND;TZID=Europe/Belgrade:20261125T120000
END:VEVENT
BEGIN:VEVENT
UID:weekly@x
SUMMARY:Weekly sync
STATUS:CANCELLED
RECURRENCE-ID;TZID=Europe/Belgrade:20261208T100000
DTSTART;TZID=Europe/Belgrade:20261208T100000
DTEND;TZID=Europe/Belgrade:20261208T110000
END:VEVENT
";

    #[test]
    fn weekly_rule_with_exdate_moved_and_cancelled_instances() {
        let starts: Vec<(String, i64)> = wide(WEEKLY).into_iter().map(|e| (e.title, e.start_ts)).collect();
        assert_eq!(
            starts,
            vec![
                ("Weekly sync".to_owned(), utc(2026, 11, 3, 9, 0)),
                ("Weekly sync".to_owned(), utc(2026, 11, 10, 9, 0)),
                // 17 Nov is an EXDATE, 24 Nov was moved to 25 Nov 11:00.
                ("Weekly sync (moved)".to_owned(), utc(2026, 11, 25, 10, 0)),
                ("Weekly sync".to_owned(), utc(2026, 12, 1, 9, 0)),
                // 8 Dec is cancelled; the rule ends with UNTIL 31 Dec.
                ("Weekly sync".to_owned(), utc(2026, 12, 15, 9, 0)),
                ("Weekly sync".to_owned(), utc(2026, 12, 22, 9, 0)),
                ("Weekly sync".to_owned(), utc(2026, 12, 29, 9, 0)),
            ]
        );
    }

    #[test]
    fn recurring_instances_have_their_own_ids_and_keep_wall_clock_across_dst() {
        let body = "\
BEGIN:VEVENT
UID:dst
SUMMARY:Weekly
DTSTART;TZID=Europe/Belgrade:20261103T100000
DTEND;TZID=Europe/Belgrade:20261103T110000
RRULE:FREQ=WEEKLY;BYDAY=TU
END:VEVENT
";
        // 30 March 2027 is after the clocks went forward (28 March): 10:00 is UTC+2 then.
        let march = between(body, utc(2027, 3, 29, 0, 0), utc(2027, 3, 31, 0, 0));
        assert_eq!(march.len(), 1);
        assert_eq!(march[0].start_ts, utc(2027, 3, 30, 8, 0));
        assert_eq!(march[0].id, format!("dst@{}", utc(2027, 3, 30, 8, 0)));
        let nov = between(body, utc(2026, 11, 9, 0, 0), utc(2026, 11, 11, 0, 0));
        assert_eq!(nov[0].start_ts, utc(2026, 11, 10, 9, 0));
        assert_ne!(march[0].id, nov[0].id);
    }

    #[test]
    fn until_as_a_date_or_a_local_reading_is_accepted_and_inclusive() {
        let body = "\
BEGIN:VEVENT
UID:date-until
SUMMARY:Daily
DTSTART;TZID=Europe/Belgrade:20261201T100000
DTEND;TZID=Europe/Belgrade:20261201T103000
RRULE:FREQ=DAILY;UNTIL=20261203
END:VEVENT
BEGIN:VEVENT
UID:local-until
SUMMARY:Daily local
DTSTART;TZID=Europe/Belgrade:20261201T110000
DTEND;TZID=Europe/Belgrade:20261201T113000
RRULE:FREQ=DAILY;UNTIL=20261202T110000
END:VEVENT
";
        let events = wide(body);
        let days = |t: &str| events.iter().filter(|e| e.title == t).count();
        assert_eq!(days("Daily"), 3, "1, 2 and 3 December");
        assert_eq!(days("Daily local"), 2, "UNTIL names the last start");
    }

    #[test]
    fn count_interval_and_rdate() {
        let body = "\
BEGIN:VEVENT
UID:count
SUMMARY:Three times
DTSTART:20261201T080000Z
DTEND:20261201T083000Z
RRULE:FREQ=DAILY;INTERVAL=2;COUNT=3
RDATE:20261215T080000Z
END:VEVENT
BEGIN:VEVENT
UID:plain-rdate
SUMMARY:Plain with RDATE
DTSTART:20261210T080000Z
DTEND:20261210T083000Z
RDATE:20261212T080000Z,20261214T080000Z
END:VEVENT
";
        let events = wide(body);
        let starts = |t: &str| -> Vec<i64> { events.iter().filter(|e| e.title == t).map(|e| e.start_ts).collect() };
        assert_eq!(
            starts("Three times"),
            vec![utc(2026, 12, 1, 8, 0), utc(2026, 12, 3, 8, 0), utc(2026, 12, 5, 8, 0), utc(2026, 12, 15, 8, 0)]
        );
        assert_eq!(
            starts("Plain with RDATE"),
            vec![utc(2026, 12, 10, 8, 0), utc(2026, 12, 12, 8, 0), utc(2026, 12, 14, 8, 0)]
        );
    }

    #[test]
    fn all_day_weekly_rule_with_a_date_exdate() {
        let body = "\
BEGIN:VEVENT
UID:allday-weekly
SUMMARY:Focus day
DTSTART;VALUE=DATE:20261204
DTEND;VALUE=DATE:20261205
RRULE:FREQ=WEEKLY;COUNT=4
EXDATE;VALUE=DATE:20261211
END:VEVENT
";
        let events = wide(body);
        let starts: Vec<i64> = events.iter().map(|e| e.start_ts).collect();
        assert_eq!(starts, vec![local(2026, 12, 4, 0, 0), local(2026, 12, 18, 0, 0), local(2026, 12, 25, 0, 0)]);
        assert!(events.iter().all(|e| e.all_day));
    }

    #[test]
    fn cancelled_event_is_dropped() {
        let body = "\
BEGIN:VEVENT
UID:gone
SUMMARY:Cancelled
STATUS:CANCELLED
DTSTART:20261201T080000Z
DTEND:20261201T090000Z
END:VEVENT
BEGIN:VEVENT
UID:kept
SUMMARY:Kept
STATUS:TENTATIVE
DTSTART:20261201T100000Z
DTEND:20261201T110000Z
END:VEVENT
";
        let events = wide(body);
        assert_eq!(events.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), vec!["Kept"]);
    }

    #[test]
    fn only_instances_overlapping_the_window_are_returned() {
        let body = "\
BEGIN:VEVENT
UID:before
SUMMARY:Before
DTSTART:20261201T080000Z
DTEND:20261201T090000Z
END:VEVENT
BEGIN:VEVENT
UID:running
SUMMARY:Running
DTSTART:20261201T090000Z
DTEND:20261201T120000Z
END:VEVENT
BEGIN:VEVENT
UID:inside
SUMMARY:Inside
DTSTART:20261201T130000Z
DTEND:20261201T140000Z
END:VEVENT
BEGIN:VEVENT
UID:after
SUMMARY:After
DTSTART:20261201T160000Z
DTEND:20261201T170000Z
END:VEVENT
BEGIN:VEVENT
UID:daily
SUMMARY:Daily
DTSTART:20261130T110000Z
DTEND:20261130T123000Z
RRULE:FREQ=DAILY
END:VEVENT
";
        let titles: Vec<String> = between(body, utc(2026, 12, 1, 11, 0), utc(2026, 12, 1, 15, 0))
            .into_iter()
            .map(|e| e.title)
            .collect();
        // "Before" ended at 09:00; "Running" is still on at 11:00; the 1 Dec instance of "Daily"
        // started at 11:00 (the 30 Nov one is long over).
        assert_eq!(titles, vec!["Running", "Daily", "Inside"]);
    }

    #[test]
    fn long_recurring_history_is_cheap_and_correct() {
        let body = "\
BEGIN:VEVENT
UID:old
SUMMARY:Standup
DTSTART;TZID=Europe/Belgrade:20150105T093000
DTEND;TZID=Europe/Belgrade:20150105T094500
RRULE:FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR
END:VEVENT
";
        // 1 Dec 2026 is a Tuesday.
        let events = between(body, utc(2026, 12, 1, 0, 0), utc(2026, 12, 2, 23, 59));
        assert_eq!(events.iter().map(|e| e.start_ts).collect::<Vec<_>>(), vec![utc(2026, 12, 1, 8, 30), utc(2026, 12, 2, 8, 30)]);
    }

    #[test]
    fn override_without_its_series_still_shows() {
        let body = "\
BEGIN:VEVENT
UID:orphan
SUMMARY:Only the exception
RECURRENCE-ID:20261201T080000Z
DTSTART:20261201T090000Z
DTEND:20261201T100000Z
END:VEVENT
";
        let events = wide(body);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].start_ts, utc(2026, 12, 1, 9, 0));
    }

    #[test]
    fn an_unreadable_rule_shows_the_event_once() {
        let body = "\
BEGIN:VEVENT
UID:bad-rule
SUMMARY:Odd rule
DTSTART:20261201T090000Z
DTEND:20261201T100000Z
RRULE:FREQ=SOMETIMES
END:VEVENT
";
        assert_eq!(wide(body).len(), 1);
    }

    #[test]
    fn folded_lines_including_a_split_multibyte_character() {
        let mut bytes = b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:fold\r\nDTSTART:20261201T090000Z\r\n".to_vec();
        // "Ka" + first byte of the two-byte "s with caron", fold, second byte + "a". Then a long
        // description folded in the middle of a word.
        bytes.extend_from_slice(b"SUMMARY:Ka\xC5\r\n \xA1a\r\n");
        bytes.extend_from_slice(b"DESCRIPTION:This is a very long descri\r\n ption that was fold\r\n\ted by the writer\r\n");
        bytes.extend_from_slice(b"END:VEVENT\r\nEND:VCALENDAR\r\n");
        let events = events_between(&parse_feed(&bytes).unwrap(), 0, i64::MAX / 2);
        assert_eq!(events[0].title, "Ka\u{161}a");
        assert_eq!(events[0].notes.as_deref(), Some("This is a very long description that was folded by the writer"));
    }

    #[test]
    fn text_escapes_and_lf_only_line_endings() {
        let text = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:esc\nDTSTART:20261201T090000Z\nSUMMARY:A\\, B\\; C\\\\ D\nLOCATION:Room 1\\, Floor 2\nDESCRIPTION:line1\\nline2\\Nline3\nEND:VEVENT\nEND:VCALENDAR\n";
        let events = events_between(&parse_feed(text.as_bytes()).unwrap(), 0, i64::MAX / 2);
        assert_eq!(events[0].title, "A, B; C\\ D");
        assert_eq!(events[0].location.as_deref(), Some("Room 1, Floor 2"));
        assert_eq!(events[0].notes.as_deref(), Some("line1\nline2\nline3"));
        assert_eq!(crate::detect::classify_event(&events[0]), crate::detect::EventClass::InPerson);
    }

    #[test]
    fn meeting_link_comes_from_url_then_location_then_notes() {
        let body = "\
BEGIN:VEVENT
UID:a
SUMMARY:A
DTSTART:20261201T090000Z
URL:https://zoom.us/j/111
LOCATION:https://meet.google.com/zzz-zzzz-zzz
END:VEVENT
BEGIN:VEVENT
UID:b
SUMMARY:B
DTSTART:20261201T100000Z
LOCATION:Join https://us02web.zoom.us/j/222?pwd=abc.
DESCRIPTION:Agenda at https://example.com/agenda
END:VEVENT
BEGIN:VEVENT
UID:c
SUMMARY:C
DTSTART:20261201T110000Z
DESCRIPTION:see https://example.com/agenda\\nand https://whereby.com/room
END:VEVENT
BEGIN:VEVENT
UID:d
SUMMARY:D
DTSTART:20261201T120000Z
DESCRIPTION:no links here
END:VEVENT
";
        let events = wide(body);
        let urls: Vec<Option<&str>> = events.iter().map(|e| e.url.as_deref()).collect();
        assert_eq!(
            urls,
            vec![
                Some("https://zoom.us/j/111"),
                Some("https://us02web.zoom.us/j/222?pwd=abc"),
                Some("https://whereby.com/room"),
                None
            ]
        );
    }

    #[test]
    fn duration_instead_of_dtend() {
        let body = "\
BEGIN:VEVENT
UID:dur
SUMMARY:Duration
DTSTART:20261201T090000Z
DURATION:PT1H30M
END:VEVENT
";
        let events = wide(body);
        assert_eq!(events[0].end_ts - events[0].start_ts, 5_400);
        assert_eq!(parse_duration("P1DT2H"), Some(93_600));
        assert_eq!(parse_duration("-PT15M"), Some(-900));
        assert_eq!(parse_duration("P2W"), Some(1_209_600));
        assert_eq!(parse_duration("PT"), Some(0));
        assert_eq!(parse_duration("1H"), None);
        assert_eq!(parse_duration("P1X"), None);
    }

    #[test]
    fn attendees_are_deduplicated_and_resources_skipped() {
        let body = "\
BEGIN:VEVENT
UID:att
SUMMARY:Att
DTSTART:20261201T090000Z
ATTENDEE;CN=Ana:mailto:ana@example.com
ATTENDEE;CN=Ana:MAILTO:ANA@example.com
ATTENDEE;CUTYPE=ROOM;CN=Big room:mailto:room@example.com
ATTENDEE;CN=\"\":mailto:nobody@example.com
ATTENDEE:mailto:
END:VEVENT
";
        assert_eq!(wide(body)[0].attendees, vec!["Ana", "nobody"]);
    }

    #[test]
    fn events_without_a_start_or_with_a_nonexistent_date_are_skipped() {
        let body = "\
BEGIN:VEVENT
UID:nostart
SUMMARY:No start
END:VEVENT
BEGIN:VEVENT
UID:baddate
SUMMARY:Bad date
DTSTART:20261301T090000Z
END:VEVENT
BEGIN:VEVENT
UID:fine
SUMMARY:Fine
DTSTART:20261201T090000Z
END:VEVENT
";
        let events = wide(body);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].title, "Fine");
    }

    #[test]
    fn html_is_not_a_calendar_and_an_empty_calendar_is_fine() {
        let html = "<!DOCTYPE html><html><body>Sign in</body></html>";
        assert!(matches!(parse_feed(html.as_bytes()), Err(AppError::Calendar { .. })));
        assert!(matches!(parse_feed(b""), Err(AppError::Calendar { .. })));
        let empty = parse_feed(feed_text("").as_bytes()).unwrap();
        assert_eq!(empty.len(), 0);
        assert!(events_between(&empty, 0, i64::MAX / 2).is_empty());
    }

    #[test]
    fn feed_url_is_forced_to_https_and_never_echoed() {
        let ok = |s: &str| normalize_feed_url(s).unwrap().to_string();
        assert_eq!(ok("webcal://calendar.example.com/ical/secret/basic.ics"), "https://calendar.example.com/ical/secret/basic.ics");
        assert_eq!(ok("  WEBCAL://calendar.example.com/a.ics \n"), "https://calendar.example.com/a.ics");
        assert_eq!(ok("webcals://calendar.example.com/a.ics"), "https://calendar.example.com/a.ics");
        assert_eq!(ok("https://calendar.example.com/a.ics?x=1"), "https://calendar.example.com/a.ics?x=1");
        for bad in ["", "   ", "http://calendar.example.com/secret.ics", "calendar.example.com/x.ics", "ftp://example.com/a.ics", "file:///etc/passwd", "https://"] {
            let err = normalize_feed_url(bad).expect_err(bad);
            assert!(matches!(err, AppError::Calendar { .. }), "{bad}");
            let shown = err.to_string();
            assert!(bad.trim().is_empty() || !shown.contains(bad.trim()), "the message repeats the address: {shown}");
        }
    }
}
