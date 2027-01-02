//! Finding files through the index Windows already keeps. Nothing is indexed here.
use windows::core::*;
use windows::Storage::Search::*;
use windows::Storage::*;

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub name: String,
    pub path: String,
    pub folder: bool,
}

/// Files and folders under the user's profile whose name contains every word of `query`.
pub fn search(query: &str, max: usize) -> Result<Vec<Hit>> {
    if max == 0 {
        return Ok(vec![]);
    }
    let Some((home, names)) = home().zip(names(query)) else { return Ok(vec![]) };
    find(&home, &names, max)
}
/// The same everywhere else, for those who let Windows index more than their own folders. A disk it does not index has
/// nothing to say, and says so at once.
pub fn elsewhere(query: &str, max: usize) -> Vec<Hit> {
    elsewhere_while(query, max, || true)
}

pub fn elsewhere_while(query: &str, max: usize, current: impl Fn() -> bool) -> Vec<Hit> {
    if max == 0 || !current() {
        return vec![];
    }
    let Some((home, names)) = home().zip(names(query)) else { return vec![] };
    let filter = format!("{names} AND NOT System.ItemPathDisplay:~<\"{home}\\\"");
    other_drives(crate::stats::fixed(), max, current, |disk, count| find(&format!("{disk}:\\"), &filter, count).unwrap_or_default())
}

fn other_drives(disks: impl IntoIterator<Item = char>, max: usize, current: impl Fn() -> bool, mut scan: impl FnMut(char, usize) -> Vec<Hit>) -> Vec<Hit> {
    let mut out = vec![];
    for disk in disks {
        if out.len() >= max || !current() {
            break;
        }
        out.extend(scan(disk, max - out.len()));
    }
    out
}

/// What programs keep for themselves, and shortcuts to apps, which are found as apps.
fn useful(path: &str) -> bool {
    std::path::Path::new(path).is_absolute()
        && !path.chars().any(char::is_control)
        && !path.split(['\\', '/']).any(|s| s == ".." || s.eq_ignore_ascii_case("AppData") || s.eq_ignore_ascii_case("Start Menu"))
}

fn home() -> Option<String> {
    std::env::var("USERPROFILE").ok().filter(|h| std::path::Path::new(h).is_absolute() && !h.contains('"') && !h.chars().any(char::is_control))
}
/// Limit only index lookups. A pasted document can still be edited in Start.
pub fn eligible(query: &str) -> bool {
    query.len() <= 1024 && query.chars().nth(1).is_some() && query.split_whitespace().nth(32).is_none()
}

/// The question to the index: every word somewhere in the name.
fn names(query: &str) -> Option<String> {
    if !eligible(query) {
        return None;
    }
    let mut filter = String::new();
    for word in query.split_whitespace() {
        let mut literal = word.chars().filter(|&c| !c.is_control() && !matches!(c, '"' | '*' | '?' | '(' | ')' | ':' | '\\')).peekable();
        if literal.peek().is_none() {
            continue;
        }
        if !filter.is_empty() {
            filter.push_str(" AND ");
        }
        filter.push_str("System.FileName:~=\"");
        filter.extend(literal);
        filter.push('"');
    }
    (!filter.is_empty()).then_some(filter)
}

fn find(dir: &str, filter: &str, max: usize) -> Result<Vec<Hit>> {
    let o = QueryOptions::new()?;
    o.SetFolderDepth(FolderDepth::Deep)?;
    o.SetIndexerOption(IndexerOption::OnlyUseIndexer)?;
    o.SetUserSearchFilter(&HSTRING::from(filter))?;
    let sort = o.SortOrder()?;
    sort.Clear()?;
    sort.Append(&SortEntry { PropertyName: h!("System.DateModified").clone(), AscendingOrder: false })?;
    let dir = StorageFolder::GetFolderFromPathAsync(&HSTRING::from(dir))?.join()?;
    let items = dir.CreateItemQueryWithOptions(&o)?.GetItemsAsync(0, max as u32)?.join()?;
    Ok(items
        .into_iter()
        .filter_map(|i| Some(Hit { name: i.Name().ok()?.to_string(), path: i.Path().ok()?.to_string(), folder: i.IsOfType(StorageItemTypes::Folder).unwrap_or(false) }))
        .filter(|h| useful(&h.path))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_terms_are_bounded_literals() {
        assert!(names("\"*?\0():\\").is_none());
        assert_eq!(names("мой\t(Łódź*) OR \"te\\st:?\"\0").unwrap(), r#"System.FileName:~="мой" AND System.FileName:~="Łódź" AND System.FileName:~="OR" AND System.FileName:~="test""#);
        assert!(names(&"x ".repeat(32)).is_some());
        assert!(names(&"x ".repeat(33)).is_none());
        assert!(names(&"я".repeat(512)).is_some());
        assert!(names(&"я".repeat(513)).is_none());
    }

    #[test]
    fn index_paths_must_be_absolute_and_skip_internal_folders_regardless_of_case() {
        for path in [r"relative\file", r"C:\User\APPDATA\Local\x", "C:/user/Start menu/file", r"C:\folder\..\file", "C:\\a\0b"] {
            assert!(!useful(path));
        }
        assert!(useful(r"C:\User\AppData Backup\Start Menu notes.md"));
    }

    #[test]
    fn cancelled_search_stops_before_touching_another_drive() {
        let active = std::cell::Cell::new(true);
        let mut visited = vec![];
        other_drives(
            ['C', 'D', 'E'],
            8,
            || active.get(),
            |drive, _| {
                visited.push(drive);
                active.set(false);
                vec![]
            },
        );
        assert_eq!(visited, ['C']);
    }
}
