//! `Issues`: the years and issues of a periodical.

use crate::ark::Ark;
use crate::error::{Error, Result};
use crate::xml::{Element, parse_bool};

/// The years for which a periodical has at least one issue online.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct IssueYears {
    /// The periodical ARK as echoed by the service.
    pub parent_ark: String,
    /// Total number of issues for the title.
    pub total_issues: Option<u32>,
    /// `true` for "UC3" periodicals (a calendar can be built).
    pub uc3: Option<bool>,
    /// Years with at least one issue, ascending.
    pub years: Vec<u16>,
}

/// One issue of a periodical.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct Issue {
    /// The ARK of the digitised issue.
    pub ark: Ark,
    /// Publication year (the one that was queried).
    pub year: u16,
    /// Day of the year (1-based), when known.
    pub day_of_year: Option<u16>,
    /// Free text label, usually `YYYY/MM/DD (A1,N2).` but not guaranteed.
    pub label: String,
}

impl Issue {
    /// The publication date computed from the year and day of year.
    pub fn date(&self) -> Option<Date> {
        Date::from_day_of_year(self.year, self.day_of_year?)
    }
}

/// A calendar date.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
pub struct Date {
    /// Year.
    pub year: u16,
    /// Month, 1-12.
    pub month: u8,
    /// Day of month, 1-31.
    pub day: u8,
}

impl Date {
    /// Builds a date from a 1-based day of year.
    pub fn from_day_of_year(year: u16, day_of_year: u16) -> Option<Date> {
        let date = jiff::civil::Date::new(i16::try_from(year).ok()?, 1, 1)
            .ok()?
            .with()
            .day_of_year(i16::try_from(day_of_year).ok()?)
            .build()
            .ok()?;
        Some(Date {
            year,
            month: date.month() as u8,
            day: date.day() as u8,
        })
    }
}

impl std::fmt::Display for Date {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

/// The issues of a periodical for one year.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct IssueList {
    /// The periodical ARK as echoed by the service.
    pub parent_ark: String,
    /// The year that was queried.
    pub year: u16,
    /// Issues, sorted by publication day.
    pub issues: Vec<Issue>,
}

/// Parses an `Issues` answer without a `date` parameter.
pub fn parse_issue_years(xml: &str) -> Result<IssueYears> {
    let root = Element::parse(xml, "Issues")?;
    if root.name != "issues" {
        return Err(Error::xml(
            "Issues",
            format!("unexpected root <{}>", root.name),
        ));
    }
    let mut years: Vec<u16> = root
        .children("year")
        .filter_map(|e| e.parse_text())
        .collect();
    years.sort_unstable();
    years.dedup();
    Ok(IssueYears {
        parent_ark: root
            .attr_any(&["parent_ark", "parentArk"])
            .unwrap_or_default()
            .to_string(),
        total_issues: root
            .attr_any(&["total_issues", "totalIssues"])
            .and_then(|s| s.parse().ok()),
        uc3: root.attr("uc3").and_then(parse_bool),
        years,
    })
}

/// Parses an `Issues` answer for one year.
pub fn parse_issue_list(xml: &str, year: u16) -> Result<IssueList> {
    let root = Element::parse(xml, "Issues")?;
    if root.name != "issues" {
        return Err(Error::xml(
            "Issues",
            format!("unexpected root <{}>", root.name),
        ));
    }
    let year = root
        .attr("date")
        .and_then(|d| d.parse().ok())
        .unwrap_or(year);
    let mut issues = Vec::new();
    for e in root.children("issue") {
        let Some(name) = e.attr("ark") else { continue };
        let ark = Ark::parse(name).map_err(|err| Error::xml("Issues", err))?;
        issues.push(Issue {
            ark,
            year,
            day_of_year: e.attr("dayOfYear").and_then(|s| s.parse().ok()),
            label: e.text(),
        });
    }
    Ok(IssueList {
        parent_ark: root
            .attr_any(&["parent_ark", "parentArk"])
            .unwrap_or_default()
            .to_string(),
        year,
        issues,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_from_day_of_year() {
        assert_eq!(
            Date::from_day_of_year(1937, 77).unwrap().to_string(),
            "1937-03-18"
        );
        assert_eq!(
            Date::from_day_of_year(1937, 364).unwrap().to_string(),
            "1937-12-30"
        );
        assert_eq!(
            Date::from_day_of_year(1936, 60).unwrap().to_string(),
            "1936-02-29"
        );
        assert_eq!(
            Date::from_day_of_year(1900, 60).unwrap().to_string(),
            "1900-03-01"
        );
        assert_eq!(Date::from_day_of_year(1937, 0), None);
        assert_eq!(Date::from_day_of_year(1937, 366), None);
    }
}
