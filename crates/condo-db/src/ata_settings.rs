//! What the minutes (ata) form remembers: who the condominium and its administrator are (kept
//! for good) and what was entered for each year's meeting (kept per year, so reopening the form
//! does not lose it). Stored in `app_settings`; no table of its own.

use std::collections::HashMap;

use rusqlite::Connection;

use crate::{settings, ServiceError, ServiceResult};

const SHORT: usize = 200;
const LONG: usize = 4000;

/// Who the condominium is and who signs for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identity {
    pub condominium: String,
    pub address: String,
    pub nipc: String,
    pub administrator: String,
    pub administrator_nif: String,
    pub cosigner: String,
    pub cosigner_nif: String,
}

/// What is entered for one year's meeting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meeting {
    /// As typed (`dd/mm/aaaa`).
    pub date: String,
    pub time: String,
    pub location: String,
    /// 0 for the first convocation, 1 for the second.
    pub convocation: u8,
    pub quorum: String,
    pub attendance: String,
}

const IDENTITY_KEYS: [&str; 7] = [
    "condo.name",
    "condo.address",
    "condo.nipc",
    "condo.admin",
    "condo.admin_nif",
    "condo.cosigner",
    "condo.cosigner_nif",
];

fn get(conn: &Connection, key: &str) -> rusqlite::Result<String> {
    Ok(settings::get(conn, key)?.unwrap_or_default())
}

fn check(value: &str, max: usize, what: &str) -> ServiceResult<String> {
    let value = value.trim();
    if value.chars().count() > max {
        return Err(ServiceError::InvalidInput(format!(
            "{what} tem mais de {max} caracteres."
        )));
    }
    Ok(value.to_owned())
}

fn put(conn: &Connection, key: &str, value: &str) -> ServiceResult<()> {
    if value.is_empty() {
        settings::delete(conn, key)?;
    } else {
        settings::set(conn, key, value)?;
    }
    Ok(())
}

pub fn load_identity(conn: &Connection) -> rusqlite::Result<Identity> {
    let [a, b, c, d, e, f, g] = IDENTITY_KEYS;
    Ok(Identity {
        condominium: get(conn, a)?,
        address: get(conn, b)?,
        nipc: get(conn, c)?,
        administrator: get(conn, d)?,
        administrator_nif: get(conn, e)?,
        cosigner: get(conn, f)?,
        cosigner_nif: get(conn, g)?,
    })
}

pub fn save_identity(conn: &Connection, identity: &Identity) -> ServiceResult<()> {
    let values = [
        check(&identity.condominium, SHORT, "O nome do condomínio")?,
        check(&identity.address, SHORT, "A morada")?,
        check(&identity.nipc, 30, "O NIPC")?,
        check(&identity.administrator, SHORT, "O nome do administrador")?,
        check(&identity.administrator_nif, 30, "O NIF do administrador")?,
        check(&identity.cosigner, SHORT, "O nome do segundo signatário")?,
        check(&identity.cosigner_nif, 30, "O NIF do segundo signatário")?,
    ];
    for (key, value) in IDENTITY_KEYS.iter().zip(&values) {
        put(conn, key, value)?;
    }
    Ok(())
}

fn meeting_key(year: i32, field: &str) -> String {
    format!("ata.{year}.{field}")
}

pub fn load_meeting(conn: &Connection, year: i32) -> rusqlite::Result<Meeting> {
    let field = |name: &str| get(conn, &meeting_key(year, name));
    Ok(Meeting {
        date: field("date")?,
        time: field("time")?,
        location: field("location")?,
        convocation: u8::from(field("convocation")? == "2"),
        quorum: field("quorum")?,
        attendance: field("attendance")?,
    })
}

pub fn save_meeting(conn: &Connection, year: i32, meeting: &Meeting) -> ServiceResult<()> {
    let fields = [
        ("date", check(&meeting.date, 30, "A data")?),
        ("time", check(&meeting.time, 30, "A hora")?),
        ("location", check(&meeting.location, SHORT, "O local")?),
        (
            "convocation",
            if meeting.convocation == 1 { "2" } else { "1" }.to_owned(),
        ),
        ("quorum", check(&meeting.quorum, 30, "O quórum")?),
        (
            "attendance",
            check(&meeting.attendance, LONG, "A lista de presenças")?,
        ),
    ];
    for (name, value) in &fields {
        put(conn, &meeting_key(year, name), value)?;
    }
    Ok(())
}

fn text_key(year: i32, name: &str) -> String {
    format!("ata.{year}.text.{name}")
}

/// The paragraphs of the year's ata that were rewritten by hand, by name. A paragraph that was
/// never touched is absent: it follows the data.
pub fn load_texts(
    conn: &Connection,
    year: i32,
    names: &[&str],
) -> rusqlite::Result<HashMap<String, String>> {
    let mut found = HashMap::new();
    for name in names {
        if let Some(text) = settings::get(conn, &text_key(year, name))? {
            found.insert((*name).to_owned(), text);
        }
    }
    Ok(found)
}

/// Stores the rewritten paragraphs; `None` (or blank text) forgets the rewrite.
pub fn save_texts(
    conn: &Connection,
    year: i32,
    texts: &[(&str, Option<&str>)],
) -> ServiceResult<()> {
    let mut checked = Vec::new();
    for (name, text) in texts {
        let text = match text.map(str::trim) {
            Some(t) if !t.is_empty() => Some(check(t, LONG, "O texto da ata")?),
            _ => None,
        };
        checked.push((text_key(year, name), text));
    }
    for (key, text) in &checked {
        match text {
            Some(text) => settings::set(conn, key, text)?,
            None => settings::delete(conn, key)?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open_in_memory;

    #[test]
    fn identity_and_meeting_round_trip_and_blank_clears() {
        let conn = open_in_memory().unwrap();
        assert_eq!(load_identity(&conn).unwrap(), Identity::default());
        let identity = Identity {
            condominium: " Edifício A ".into(),
            nipc: "123".into(),
            ..Identity::default()
        };
        save_identity(&conn, &identity).unwrap();
        let loaded = load_identity(&conn).unwrap();
        assert_eq!(loaded.condominium, "Edifício A");
        save_identity(&conn, &Identity::default()).unwrap();
        assert_eq!(load_identity(&conn).unwrap(), Identity::default());

        let meeting = Meeting {
            date: "08/03/2025".into(),
            convocation: 1,
            attendance: "A - Ana\nB - Rui".into(),
            ..Meeting::default()
        };
        save_meeting(&conn, 2024, &meeting).unwrap();
        assert_eq!(load_meeting(&conn, 2024).unwrap(), meeting);
        assert_eq!(load_meeting(&conn, 2023).unwrap(), Meeting::default());
    }

    #[test]
    fn rewritten_paragraphs_are_kept_per_year_and_can_be_forgotten() {
        let conn = open_in_memory().unwrap();
        let names = ["accounts", "other"];
        assert!(load_texts(&conn, 2024, &names).unwrap().is_empty());
        save_texts(
            &conn,
            2024,
            &[("accounts", Some("  Contas.  ")), ("other", None)],
        )
        .unwrap();
        let loaded = load_texts(&conn, 2024, &names).unwrap();
        assert_eq!(loaded.get("accounts").map(String::as_str), Some("Contas."));
        assert!(!loaded.contains_key("other"));
        assert!(load_texts(&conn, 2023, &names).unwrap().is_empty());
        save_texts(&conn, 2024, &[("accounts", Some("   "))]).unwrap();
        assert!(load_texts(&conn, 2024, &names).unwrap().is_empty());
        let long = "x".repeat(LONG + 1);
        assert!(save_texts(&conn, 2024, &[("other", Some(&long))]).is_err());
    }

    #[test]
    fn too_long_text_is_refused() {
        let conn = open_in_memory().unwrap();
        let identity = Identity {
            address: "x".repeat(SHORT + 1),
            ..Identity::default()
        };
        assert!(matches!(
            save_identity(&conn, &identity),
            Err(ServiceError::InvalidInput(_))
        ));
    }
}
