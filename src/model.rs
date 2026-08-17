//! What a `.mpp` yields once it has been read.
//!
//! This is deliberately its own model rather than any particular scheduler's:
//! it says what the file contained, and leaves interpretation to the caller.

/// Which end of each task a dependency ties together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    FinishToStart,
    StartToStart,
    FinishToFinish,
    StartToFinish,
}

impl LinkKind {
    /// Project stores the kind as a small number.
    pub fn from_code(code: u16) -> LinkKind {
        match code {
            0 => LinkKind::FinishToFinish,
            2 => LinkKind::StartToFinish,
            3 => LinkKind::StartToStart,
            _ => LinkKind::FinishToStart,
        }
    }
}

/// How a task is pinned to the calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Constraint {
    AsSoonAsPossible,
    AsLateAsPossible,
    MustStartOn,
    MustFinishOn,
    StartNoEarlierThan,
    StartNoLaterThan,
    FinishNoEarlierThan,
    FinishNoLaterThan,
}

impl Constraint {
    pub fn from_code(code: u16) -> Constraint {
        match code {
            1 => Constraint::AsLateAsPossible,
            2 => Constraint::MustStartOn,
            3 => Constraint::MustFinishOn,
            4 => Constraint::StartNoEarlierThan,
            5 => Constraint::StartNoLaterThan,
            6 => Constraint::FinishNoEarlierThan,
            7 => Constraint::FinishNoLaterThan,
            _ => Constraint::AsSoonAsPossible,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Task {
    /// The identifier the file uses to refer to this task.
    pub uid: u32,
    /// Its position in the plan as the author saw it.
    pub id: Option<u32>,
    pub name: Option<String>,
    pub notes: Option<String>,
    /// One-based, as Project counts it.
    pub outline_level: Option<u32>,
    pub is_summary: bool,
    pub is_milestone: bool,
    pub start: Option<chrono::NaiveDateTime>,
    pub finish: Option<chrono::NaiveDateTime>,
    /// Working minutes.
    pub duration_minutes: Option<i64>,
    pub percent_complete: Option<u8>,
    pub constraint: Option<Constraint>,
    pub constraint_date: Option<chrono::NaiveDateTime>,
    pub deadline: Option<chrono::NaiveDateTime>,
    pub predecessors: Vec<Predecessor>,
}

#[derive(Debug, Clone, Copy)]
pub struct Predecessor {
    pub uid: u32,
    pub kind: LinkKind,
    /// Working minutes; negative overlaps.
    pub lag_minutes: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Resource {
    pub uid: u32,
    pub name: Option<String>,
    pub initials: Option<String>,
    pub group: Option<String>,
    pub standard_rate: Option<f64>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Booking {
    pub task_uid: u32,
    pub resource_uid: u32,
    /// 1.0 is one full-time unit.
    pub units: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct Properties {
    pub title: Option<String>,
    pub author: Option<String>,
    pub company: Option<String>,
    pub start: Option<chrono::NaiveDateTime>,
    pub finish: Option<chrono::NaiveDateTime>,
    /// Working minutes in one day, as the plan defines it.
    pub minutes_per_day: Option<i64>,
    pub minutes_per_week: Option<i64>,
}

/// Everything read out of one file.
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub properties: Properties,
    pub tasks: Vec<Task>,
    pub resources: Vec<Resource>,
    pub bookings: Vec<Booking>,
    /// Which generation of the format the file used.
    pub written_by: String,
    /// Fields the reader could not make sense of, for reporting.
    pub warnings: Vec<String>,
}

impl Plan {
    /// Tasks in the order the author saw them, without Project's own summary
    /// row for the whole plan.
    pub fn ordered_tasks(&self) -> Vec<&Task> {
        let mut rows: Vec<&Task> = self.tasks.iter().filter(|t| t.uid != 0).collect();
        rows.sort_by_key(|t| t.id.unwrap_or(u32::MAX));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_kinds_cover_every_code_project_writes() {
        assert_eq!(LinkKind::from_code(0), LinkKind::FinishToFinish);
        assert_eq!(LinkKind::from_code(1), LinkKind::FinishToStart);
        assert_eq!(LinkKind::from_code(2), LinkKind::StartToFinish);
        assert_eq!(LinkKind::from_code(3), LinkKind::StartToStart);
        // Anything unexpected falls back to the overwhelmingly common one.
        assert_eq!(LinkKind::from_code(99), LinkKind::FinishToStart);
    }

    #[test]
    fn constraints_cover_every_code_project_writes() {
        let expected = [
            Constraint::AsSoonAsPossible,
            Constraint::AsLateAsPossible,
            Constraint::MustStartOn,
            Constraint::MustFinishOn,
            Constraint::StartNoEarlierThan,
            Constraint::StartNoLaterThan,
            Constraint::FinishNoEarlierThan,
            Constraint::FinishNoLaterThan,
        ];
        for (code, want) in expected.iter().enumerate() {
            assert_eq!(Constraint::from_code(code as u16), *want);
        }
    }

    #[test]
    fn the_project_summary_row_is_left_out_and_the_rest_are_ordered() {
        let plan = Plan {
            tasks: vec![
                Task { uid: 0, id: Some(0), ..Default::default() },
                Task { uid: 7, id: Some(2), ..Default::default() },
                Task { uid: 3, id: Some(1), ..Default::default() },
            ],
            ..Default::default()
        };
        let rows = plan.ordered_tasks();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].uid, 3);
        assert_eq!(rows[1].uid, 7);
    }
}
