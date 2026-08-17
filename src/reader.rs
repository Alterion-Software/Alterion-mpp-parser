//! Turning the raw blocks into a plan.
//!
//! Each table in the file is the same shape: a fixed-width part for numbers and
//! dates, and a variable-width part for text. Which byte of the fixed part
//! holds which field is not constant between versions of Project, so the file
//! carries its own **field map** in the table's properties. This reader reads
//! that map rather than assuming offsets, which is what lets one implementation
//! cope with files from several releases.
//!
//! Where a field cannot be located the value is simply left unset and a note is
//! added to [`Plan::warnings`]. A plan that opens with some columns blank is
//! more use than one that refuses to open at all.

use std::io::{Read, Seek};

use crate::blocks::{
    i32_at, u16_at, u32_at, utf16_at, FixedData, FixedMeta, Props, VarData, VarMeta,
};
use crate::container::Container;
use crate::model::{Booking, Constraint, LinkKind, Plan, Predecessor, Properties, Resource, Task};
use crate::MppError;

/// Storages holding each table.
const TASKS: &str = "TBkndTask";
const RESOURCES: &str = "TBkndRsc";
const BOOKINGS: &str = "TBkndAssn";
/// Storage holding the dependencies between tasks.
const DEPENDENCIES: &str = "TBkndCons";

/// Properties keys holding each table's field map. Two are tried because the
/// key moved between releases.
const TASK_MAP_KEYS: [u32; 2] = [131_092, 50_331_668];
const RESOURCE_MAP_KEYS: [u32; 2] = [131_093, 50_331_669];
const BOOKING_MAP_KEYS: [u32; 2] = [131_095, 50_331_671];

/// The upper half of a field's type word says which table it belongs to.
const TASK_BASE: u32 = 0x0B40_0000;
const RESOURCE_BASE: u32 = 0x0C40_0000;
const BOOKING_BASE: u32 = 0x0F40_0000;

/// Working minutes in a day, when the file does not say.
/// Project counts days from the start of 1984.
const EPOCH_YEAR: i32 = 1984;

/// The value Project writes where there is no date.
const NO_DATE: u16 = 0xFFFF;

/// Read one of Project's timestamps.
///
/// A timestamp is two halves: the time of day in tenths of a minute, then the
/// number of days since the start of 1984. So a task starting at eight in the
/// morning stores 4800, and one finishing at five stores 10200.
fn read_datetime(bytes: &[u8]) -> Option<chrono::NaiveDateTime> {
    let tenths = u16_at(bytes, 0)?;
    let days = u16_at(bytes, 2)?;
    if days == 0 || days == NO_DATE {
        return None;
    }
    let date = chrono::NaiveDate::from_ymd_opt(EPOCH_YEAR, 1, 1)?
        + chrono::Duration::days(days as i64);
    Some(date.and_hms_opt(0, 0, 0)? + chrono::Duration::minutes(tenths as i64 / 10))
}

/// Where a field's value is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Location {
    /// In a record of one of the two fixed-width streams.
    Fixed { block: usize, offset: usize },
    /// In the variable-width stream, under this key.
    Var { key: u16 },
    /// A flag packed into the table's metadata, which is not read here.
    Meta,
}

/// Where each field of a table lives.
///
/// Project serialises this map into the project's properties, which is what
/// allows one reader to cope with files written by different releases: the
/// offsets are not fixed, so they are read rather than assumed.
#[derive(Debug, Default, Clone)]
struct FieldMap {
    fields: std::collections::HashMap<u16, Location>,
}

impl FieldMap {
    /// Bytes per entry.
    const ENTRY: usize = 28;
    /// An offset of this value means the field is not in the fixed data.
    const NOT_FIXED: u16 = 65535;
    /// Categories that mark a field as a metadata flag.
    const META_CATEGORIES: [u16; 2] = [0x0B, 0x64];

    fn parse(props: &Props, keys: &[u32], base: u32) -> FieldMap {
        let Some(data) = keys.iter().find_map(|key| props.bytes(*key)) else {
            return FieldMap::default();
        };

        let mut fields = std::collections::HashMap::new();
        // Fields are laid out across two fixed streams, one after the other.
        // The entries run in order, so an offset that goes backwards means the
        // list has moved on to the second stream.
        let mut block = 0usize;
        let mut previous = 0u16;
        let mut at = 0usize;

        while at + Self::ENTRY <= data.len() {
            let offset = u16_at(data, at + 4).unwrap_or(Self::NOT_FIXED);
            let type_word = u32_at(data, at + 12).unwrap_or(0);
            let category = u16_at(data, at + 20).unwrap_or(0);
            at += Self::ENTRY;

            // Entries for other tables share the stream; skip them.
            if type_word & 0x7FFF_0000 != base & 0x7FFF_0000 {
                continue;
            }
            let index = (type_word & 0xFFFF) as u16;

            let location = if Self::META_CATEGORIES.contains(&category) {
                Location::Meta
            } else if offset != Self::NOT_FIXED {
                if offset < previous {
                    block += 1;
                }
                previous = offset;
                Location::Fixed {
                    block: block.min(1),
                    offset: offset as usize,
                }
            } else if index != 0 {
                Location::Var { key: index }
            } else {
                continue;
            };

            fields.insert(index, location);
        }

        FieldMap { fields }
    }

    fn location(&self, index: u16) -> Option<Location> {
        self.fields.get(&index).copied()
    }

    fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// Every mapped field, for diagnosing a file whose layout is unexpected.
    fn entries(&self) -> Vec<(u16, Location)> {
        let mut all: Vec<(u16, Location)> =
            self.fields.iter().map(|(k, v)| (*k, *v)).collect();
        all.sort_by_key(|(k, _)| *k);
        all
    }
}

/// Describe a table's field map, for diagnosing an unexpected file.
pub fn describe_task_map<F: Read + Seek>(container: &mut Container<F>) -> Vec<String> {
    let Ok(props) = container.project_props() else {
        return vec!["no project properties".into()];
    };
    FieldMap::parse(&props, &TASK_MAP_KEYS, TASK_BASE)
        .entries()
        .iter()
        .map(|(index, location)| format!("{index} -> {location:?}"))
        .collect()
}

/// The streams that make up one table.
///
/// Fields live in one of *two* fixed-width streams, so both are loaded and the
/// field map says which to look in.
struct Table {
    fixed: [FixedData; 2],
    vars: VarData,
}

fn read_table<F: Read + Seek>(
    container: &mut Container<F>,
    storage: &str,
) -> Result<Table, MppError> {
    let load = |c: &mut Container<F>, meta: &str, data: &str| -> Result<FixedData, MppError> {
        let meta = FixedMeta::parse(&c.stream(&format!("{storage}/{meta}"))?);
        Ok(FixedData::parse(&meta, &c.stream(&format!("{storage}/{data}"))?))
    };

    let first = load(container, "FixedMeta", "FixedData")?;
    // The second stream is not always present.
    let second = load(container, "Fixed2Meta", "Fixed2Data").unwrap_or_default();

    let var_meta = VarMeta::parse(&container.stream(&format!("{storage}/VarMeta"))?);
    let vars = VarData::parse(&var_meta, &container.stream(&format!("{storage}/Var2Data"))?);

    Ok(Table {
        fixed: [first, second],
        vars,
    })
}

impl Table {
    /// The bytes of a field, wherever the map says it lives.
    fn field<'a>(&'a self, map: &FieldMap, id: u32, index: u16) -> Option<&'a [u8]> {
        match map.location(index)? {
            Location::Fixed { block, offset } => {
                let row = self.fixed.get(block)?.row(id)?;
                row.data.get(offset..)
            }
            Location::Var { key } => self.vars.bytes(id, key),
            Location::Meta => None,
        }
    }

    fn i32_field(&self, map: &FieldMap, id: u32, index: u16) -> Option<i32> {
        i32_at(self.field(map, id, index)?, 0)
    }

    fn u16_field(&self, map: &FieldMap, id: u32, index: u16) -> Option<u16> {
        u16_at(self.field(map, id, index)?, 0)
    }

    fn date_field(&self, map: &FieldMap, id: u32, index: u16) -> Option<chrono::NaiveDateTime> {
        read_datetime(self.field(map, id, index)?)
    }

    /// The first of several field indices that actually resolves.
    fn any_u16(&self, map: &FieldMap, id: u32, indices: &[u16]) -> Option<u16> {
        indices.iter().find_map(|index| self.u16_field(map, id, *index))
    }
}

/// Read everything out of an open container.
pub fn read_plan<F: Read + Seek>(container: &mut Container<F>) -> Result<Plan, MppError> {
    let mut plan = Plan {
        written_by: container.written_by.clone(),
        ..Plan::default()
    };

    // The field maps for every table are serialised into the project's own
    // properties, not into each table's.
    let project_props = container.project_props()?;
    plan.properties = read_properties(&project_props);

    if !container.has(TASKS) {
        return Err(MppError::MissingStream(TASKS.into()));
    }
    let tasks = read_table(container, TASKS)?;
    let map = FieldMap::parse(&project_props, &TASK_MAP_KEYS, TASK_BASE);
    if map.is_empty() {
        plan.warnings.push(
            "This file does not carry a field map, so only names and the outline order              could be read. Dates and durations will be recalculated from the links."
                .into(),
        );
    }
    plan.tasks = read_tasks(&tasks, &map);

    // Dependencies live in their own table, keyed by task identifier.
    if container.has(DEPENDENCIES) {
        let version = container.application_version();
        match read_table(container, DEPENDENCIES) {
            Ok(table) => attach_dependencies(&mut plan.tasks, &table, version),
            Err(e) => plan
                .warnings
                .push(format!("Dependencies could not be read: {e}")),
        }
    }

    if container.has(RESOURCES) {
        match read_table(container, RESOURCES) {
            Ok(table) => {
                let map = FieldMap::parse(&project_props, &RESOURCE_MAP_KEYS, RESOURCE_BASE);
                plan.resources = read_resources(&table, &map);
            }
            Err(e) => plan.warnings.push(format!("Resources could not be read: {e}")),
        }
    }

    if container.has(BOOKINGS) {
        match read_table(container, BOOKINGS) {
            Ok(table) => {
                let map = FieldMap::parse(&project_props, &BOOKING_MAP_KEYS, BOOKING_BASE);
                plan.bookings = read_bookings(&table, &map);
            }
            Err(e) => plan.warnings.push(format!("Assignments could not be read: {e}")),
        }
    }

    Ok(plan)
}

// ------------------------------------------------------------- properties

fn read_properties(_props: &Props) -> Properties {
    // The plan's own title and working-time settings have not been located
    // reliably yet, so they are left for the caller to default.
    Properties::default()
}

// ------------------------------------------------------------------ tasks

/// Field indices used by the task table.
mod task_field {
    pub const NOTES: u16 = 15;
    pub const CONSTRAINT_TYPE: u16 = 17;
    pub const CONSTRAINT_DATE: u16 = 18;
    pub const DURATION: u16 = 29;
    pub const PERCENT_COMPLETE: u16 = 32;
    pub const START: u16 = 35;
    pub const FINISH: u16 = 36;
    /// Files disagree on which index carries the outline level, so both are
    /// tried in turn.
    pub const OUTLINE_LEVEL: [u16; 2] = [249, 85];
    pub const DEADLINE: u16 = 437;
}

/// Names turn up under either of two variable-data keys depending on the row,
/// so both are tried.
const VAR_NAME: [u16; 2] = [6, 1380];

fn read_tasks(table: &Table, map: &FieldMap) -> Vec<Task> {
    table.fixed[0]
        .rows
        .iter()
        // A task the user deleted stays in the stream with its metadata flag
        // set, the same as a deleted dependency. Nothing else is left of it:
        // no name, no dates, no variable data at all, and its position is one
        // already taken by a row that still exists. Keeping them turns up as a
        // run of blank rows part way down the plan.
        .filter(|row| row.flag == 0)
        .map(|row| {
            let uid = row.id;

            // Durations are held in tenths of a minute.
            let duration_minutes = table
                .i32_field(map, uid, task_field::DURATION)
                .map(|raw| (raw as i64 / 10).max(0));

            let name = VAR_NAME.iter().find_map(|key| table.vars.text(uid, *key));
            let notes = table.vars.text(uid, task_field::NOTES);

            let constraint = table
                .u16_field(map, uid, task_field::CONSTRAINT_TYPE)
                .map(Constraint::from_code);

            Task {
                uid,
                id: row.position,
                name,
                notes,
                outline_level: table
                    .any_u16(map, uid, &task_field::OUTLINE_LEVEL)
                    .map(|v| v as u32),
                is_summary: false,
                is_milestone: duration_minutes == Some(0),
                start: table.date_field(map, uid, task_field::START),
                finish: table.date_field(map, uid, task_field::FINISH),
                duration_minutes,
                percent_complete: table
                    .u16_field(map, uid, task_field::PERCENT_COMPLETE)
                    .map(|v| v.min(100) as u8),
                constraint,
                constraint_date: table.date_field(map, uid, task_field::CONSTRAINT_DATE),
                deadline: table.date_field(map, uid, task_field::DEADLINE),
                predecessors: Vec::new(),
            }
        })
        .collect()
}

// ----------------------------------------------------------- dependencies

/// Read the dependency table and hang each link off its successor.
///
/// A record is twenty bytes: its own identifier, the predecessor, the
/// successor, the kind of link, and the lag. Lag is held in tenths of a
/// minute, the same as a duration.
///
/// Where the lag sits moved between releases, so the version that wrote the
/// file decides which pair of offsets to read.
fn attach_dependencies(tasks: &mut [Task], table: &Table, version: u32) {
    /// Offsets within a dependency record.
    const PREDECESSOR: usize = 4;
    const SUCCESSOR: usize = 8;
    const KIND: usize = 12;

    let lag_at = if version > 14 { 14 } else { 16 };

    for row in &table.fixed[0].rows {
        // A link the user deleted stays in the stream; its flag word says so.
        if row.flag != 0 {
            continue;
        }
        let data = &row.data;
        let (Some(predecessor), Some(successor)) =
            (u32_at(data, PREDECESSOR), u32_at(data, SUCCESSOR))
        else {
            continue;
        };
        // A record pointing at nothing, or at itself, is not a dependency.
        if predecessor == 0 || successor == 0 || predecessor == successor {
            continue;
        }
        let Some(task) = tasks.iter_mut().find(|t| t.uid == successor) else {
            continue;
        };
        if task.predecessors.iter().any(|p| p.uid == predecessor) {
            continue;
        }

        task.predecessors.push(Predecessor {
            uid: predecessor,
            kind: LinkKind::from_code(u16_at(data, KIND).unwrap_or(1)),
            lag_minutes: i32_at(data, lag_at).map(|v| v as i64 / 10).unwrap_or(0),
        });
    }
}

// -------------------------------------------------------------- resources

fn read_resources(table: &Table, map: &FieldMap) -> Vec<Resource> {
    /// Field indices a resource's text is stored under.
    ///
    /// The low index holds the initials, not the name, and every resource has
    /// initials whether or not it has been named. Reading it as the name is
    /// the reason a resource list can come back as a column of single letters.
    const VAR_NAME: [u16; 2] = [739, 1];
    const INITIALS: u16 = 1;
    const GROUP: u16 = 3;

    table.fixed[0]
        .rows
        .iter()
        // Deleted resources linger the same way deleted tasks do.
        .filter(|row| row.flag == 0)
        .map(|row| {
            let name = VAR_NAME.iter().find_map(|key| {
                table
                    .field(map, row.id, *key)
                    .and_then(|bytes| utf16_at(bytes, 0))
                    .filter(|text: &String| !text.is_empty())
                    .or_else(|| table.vars.text(row.id, *key))
            });
            Resource {
                uid: row.id,
                name,
                initials: table.vars.text(row.id, INITIALS),
                group: table.vars.text(row.id, GROUP),
                standard_rate: None,
            }
        })
        .filter(|r| r.name.is_some())
        .collect()
}

// --------------------------------------------------------------- bookings

fn read_bookings(table: &Table, map: &FieldMap) -> Vec<Booking> {
    /// Field indices used by the assignment table.
    const TASK_UID: u16 = 1;
    const RESOURCE_UID: u16 = 2;
    const UNITS: u16 = 7;

    table.fixed[0]
        .rows
        .iter()
        // As do deleted assignments.
        .filter(|row| row.flag == 0)
        .filter_map(|row| {
            let task_uid = table.i32_field(map, row.id, TASK_UID)? as u32;
            let resource_uid = table.i32_field(map, row.id, RESOURCE_UID)? as u32;
            Some(Booking {
                task_uid,
                resource_uid,
                // Units are held as a percentage.
                units: table
                    .i32_field(map, row.id, UNITS)
                    .map(|v| v as f64 / 100.0)
                    .filter(|v| *v > 0.0),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::FixedRow;

    /// A timestamp as Project writes it: tenths of a minute, then days.
    fn stamp(tenths: u16, days: u16) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&tenths.to_le_bytes());
        b.extend_from_slice(&days.to_le_bytes());
        b
    }

    #[test]
    fn a_timestamp_is_a_time_of_day_and_a_day_count() {
        // 4800 tenths of a minute is 480 minutes, so eight in the morning.
        let at = read_datetime(&stamp(4800, 1)).unwrap();
        assert_eq!(at.date(), chrono::NaiveDate::from_ymd_opt(1984, 1, 2).unwrap());
        assert_eq!(at.time(), chrono::NaiveTime::from_hms_opt(8, 0, 0).unwrap());

        // 10200 is 1020 minutes, so five in the afternoon.
        let at = read_datetime(&stamp(10200, 1)).unwrap();
        assert_eq!(at.time(), chrono::NaiveTime::from_hms_opt(17, 0, 0).unwrap());
    }

    #[test]
    fn a_real_start_date_decodes_to_the_day_it_should() {
        // Taken from a plan written by Project 2016: day 15283 at 08:00.
        let at = read_datetime(&stamp(4800, 15283)).unwrap();
        assert_eq!(
            at.format("%Y-%m-%d %H:%M").to_string(),
            "2025-11-04 08:00"
        );
    }

    #[test]
    fn the_absent_date_sentinels_yield_nothing() {
        assert!(read_datetime(&stamp(0, 0)).is_none());
        assert!(read_datetime(&stamp(4800, 0xFFFF)).is_none());
        assert!(read_datetime(&[]).is_none());
        assert!(read_datetime(&[0, 0]).is_none(), "a truncated value is not a date");
    }

    #[test]
    fn a_field_map_without_entries_reports_itself_empty() {
        assert!(FieldMap::parse(&Props::default(), &TASK_MAP_KEYS, TASK_BASE).is_empty());
    }

    /// One 28 byte field map entry.
    fn map_entry(offset: u16, type_word: u32, category: u16) -> Vec<u8> {
        let mut e = vec![0u8; 28];
        e[4..6].copy_from_slice(&offset.to_le_bytes());
        e[12..16].copy_from_slice(&type_word.to_le_bytes());
        e[20..22].copy_from_slice(&category.to_le_bytes());
        e
    }

    /// Wrap field map bytes in a properties stream under the task map key.
    fn map_props(entries: &[u8]) -> Props {
        let mut stream = vec![0u8; 16];
        stream[12..14].copy_from_slice(&1u16.to_le_bytes());
        stream.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        stream.extend_from_slice(&TASK_MAP_KEYS[0].to_le_bytes());
        stream.extend_from_slice(&0u32.to_le_bytes());
        stream.extend_from_slice(entries);
        Props::parse(&stream)
    }

    #[test]
    fn a_field_map_places_fields_in_fixed_or_variable_data() {
        let mut entries = Vec::new();
        // Field 29 at offset 84 of the fixed data.
        entries.extend_from_slice(&map_entry(84, TASK_BASE | 29, 0));
        // Field 6 has the sentinel offset, so it lives in the variable data.
        entries.extend_from_slice(&map_entry(FieldMap::NOT_FIXED, TASK_BASE | 6, 0));
        // Field 19 is a flag in the metadata.
        entries.extend_from_slice(&map_entry(10, TASK_BASE | 19, 0x0B));

        let map = FieldMap::parse(&map_props(&entries), &TASK_MAP_KEYS, TASK_BASE);
        assert_eq!(map.location(29), Some(Location::Fixed { block: 0, offset: 84 }));
        assert_eq!(map.location(6), Some(Location::Var { key: 6 }));
        assert_eq!(map.location(19), Some(Location::Meta));
    }

    #[test]
    fn entries_belonging_to_another_table_are_ignored() {
        let mut entries = Vec::new();
        entries.extend_from_slice(&map_entry(84, TASK_BASE | 29, 0));
        // A resource field sharing the same stream.
        entries.extend_from_slice(&map_entry(12, RESOURCE_BASE | 29, 0));

        let map = FieldMap::parse(&map_props(&entries), &TASK_MAP_KEYS, TASK_BASE);
        assert_eq!(
            map.location(29),
            Some(Location::Fixed { block: 0, offset: 84 }),
            "the task entry must win, not the resource one"
        );
    }

    #[test]
    fn an_offset_that_goes_backwards_moves_on_to_the_second_block() {
        // Offsets climb through the first stream, then restart in the second.
        let mut entries = Vec::new();
        entries.extend_from_slice(&map_entry(84, TASK_BASE | 29, 0));
        entries.extend_from_slice(&map_entry(96, TASK_BASE | 35, 0));
        entries.extend_from_slice(&map_entry(50, TASK_BASE | 1283, 0));

        let map = FieldMap::parse(&map_props(&entries), &TASK_MAP_KEYS, TASK_BASE);
        assert_eq!(map.location(35), Some(Location::Fixed { block: 0, offset: 96 }));
        assert_eq!(
            map.location(1283),
            Some(Location::Fixed { block: 1, offset: 50 }),
            "a smaller offset means the list has moved to the second stream"
        );
    }

    /// Build a dependency table from `(predecessor, successor, kind, lag)`
    /// tuples, laid out the way `TBkndCons` lays them out.
    fn dependencies(links: &[(u32, u32, u16, i32)], lag_at: usize) -> Table {
        let rows = links
            .iter()
            .enumerate()
            .map(|(index, &(pred, succ, kind, lag))| {
                let mut data = vec![0u8; 20];
                data[0..4].copy_from_slice(&(index as u32 + 1).to_le_bytes());
                data[4..8].copy_from_slice(&pred.to_le_bytes());
                data[8..12].copy_from_slice(&succ.to_le_bytes());
                data[12..14].copy_from_slice(&kind.to_le_bytes());
                data[lag_at..lag_at + 4].copy_from_slice(&lag.to_le_bytes());
                FixedRow {
                    id: pred,
                    position: Some(index as u32),
                    flag: 0,
                    data,
                }
            })
            .collect();

        Table {
            fixed: [FixedData { rows }, FixedData::default()],
            vars: VarData::default(),
        }
    }

    #[test]
    fn dependencies_are_attached_with_their_lag_in_minutes() {
        let mut tasks = vec![
            Task { uid: 1, ..Default::default() },
            Task { uid: 2, ..Default::default() },
        ];
        // Task 2 follows task 1, finish to start, with a day of lag. Lag is
        // held in tenths of a minute, so a 480 minute day is 4800.
        attach_dependencies(&mut tasks, &dependencies(&[(1, 2, 1, 4800)], 14), 15);

        assert_eq!(tasks[1].predecessors.len(), 1);
        assert_eq!(tasks[1].predecessors[0].uid, 1);
        assert_eq!(tasks[1].predecessors[0].kind, LinkKind::FinishToStart);
        assert_eq!(tasks[1].predecessors[0].lag_minutes, 480);
    }

    #[test]
    fn the_lag_moves_with_the_version_that_wrote_the_file() {
        // Project 2010 keeps the lag four bytes further along than the
        // releases after it, so reading one layout as the other invents lag
        // out of whatever happens to sit at the offset.
        let mut tasks = vec![
            Task { uid: 1, ..Default::default() },
            Task { uid: 2, ..Default::default() },
        ];
        attach_dependencies(&mut tasks, &dependencies(&[(1, 2, 1, 4800)], 16), 14);
        assert_eq!(tasks[1].predecessors[0].lag_minutes, 480);
    }

    #[test]
    fn a_dependency_naming_an_unknown_task_is_ignored() {
        let mut tasks = vec![Task { uid: 1, ..Default::default() }];
        attach_dependencies(&mut tasks, &dependencies(&[(1, 99, 1, 0)], 14), 15);
        assert!(tasks[0].predecessors.is_empty());
    }

    #[test]
    fn a_deleted_task_is_left_out() {
        // A deleted row keeps its record but loses everything else: no name, no
        // dates, and a position already taken by a row that still exists. Kept,
        // they show up as a run of blank rows part way down the plan.
        let mut rows = Vec::new();
        for (id, flag) in [(1u32, 0u16), (2, 2), (3, 0)] {
            let mut data = vec![0u8; 8];
            data[0..4].copy_from_slice(&id.to_le_bytes());
            data[4..8].copy_from_slice(&id.to_le_bytes());
            rows.push(FixedRow {
                id,
                position: Some(id),
                flag,
                data,
            });
        }
        let table = Table {
            fixed: [FixedData { rows }, FixedData::default()],
            vars: VarData::default(),
        };

        let tasks = read_tasks(&table, &FieldMap::default());
        assert_eq!(tasks.len(), 2, "the deleted row must not become a task");
        assert_eq!(tasks.iter().map(|t| t.uid).collect::<Vec<_>>(), vec![1, 3]);
    }

    #[test]
    fn a_deleted_dependency_is_left_out() {
        let mut tasks = vec![
            Task { uid: 1, ..Default::default() },
            Task { uid: 2, ..Default::default() },
        ];
        let mut table = dependencies(&[(1, 2, 1, 0)], 14);
        table.fixed[0].rows[0].flag = 1;
        attach_dependencies(&mut tasks, &table, 15);
        assert!(
            tasks[1].predecessors.is_empty(),
            "a link the user deleted is still in the stream, and must stay out"
        );
    }
}
