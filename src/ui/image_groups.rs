//! Photos sent together (same LINE group tags, same sender, one after another)
//! are drawn as one grid, like LINE does, instead of a bubble per photo.
//!
//! The first photo of a group that reaches the list owns the row. Later photos
//! of the same group are added to that row while nothing else came between
//! them. Each photo keeps its own media slot, context menu and reactions, so
//! downloads, replies, reactions and unsending still work per photo.

use super::*;
use crate::protocol::ImageGroup;
use std::collections::{BTreeMap, HashSet};

/// Width of the whole grid, in pixels.
const GRID_WIDTH: i32 = 300;
/// Space between tiles.
const GAP: i32 = 3;
/// Photos drawn in the grid; the last tile says how many more there are.
const MOST_SHOWN: usize = 9;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct GroupKey {
    from: String,
    id: String,
}

struct Grid {
    key: GroupKey,
    row: gtk::Box,
    bubble: gtk::Box,
    /// Photos by their place in the group, then id.
    members: BTreeMap<(u32, String), MessageInfo>,
    /// Tiles already built, kept across redraws so their pictures, download
    /// state and reactions stay as they are.
    tiles: HashMap<String, Tile>,
}

struct Tile {
    overlay: gtk::Overlay,
    sizer: gtk::Box,
    more: gtk::Label,
}

#[derive(Default)]
pub(super) struct ImageGrids {
    /// Grids by the id of the message that owns the row.
    grids: HashMap<String, Grid>,
    /// Row owner of every photo in a grid, the owner included.
    owners: HashMap<String, String>,
    /// Owner of the grid drawn last, while the next photo may still join it.
    tail: Option<String>,
    /// Photos whose download failed, so a rebuilt tile still says so.
    failed: HashSet<String>,
}

fn group_of(msg: &MessageInfo) -> Option<&ImageGroup> {
    let group = msg.image_group.as_ref()?;
    let plain = msg.content_type.eq_ignore_ascii_case("image")
        && !msg.id.is_empty()
        && !msg.id.starts_with("pending-")
        && !msg.decryption_failed
        && !msg.content_type.eq_ignore_ascii_case("UNSENT")
        && msg.reply_to.is_none()
        && msg.chat_event.is_none();
    (plain && group.total > 1).then_some(group)
}

fn key_of(msg: &MessageInfo) -> Option<GroupKey> {
    group_of(msg).map(|group| GroupKey {
        from: msg.from.clone(),
        id: group.id.clone(),
    })
}

fn place(msg: &MessageInfo) -> (u32, String) {
    let seq = msg.image_group.as_ref().map_or(0, |group| group.seq);
    (seq, msg.id.clone())
}

/// How many tiles go on each line of a grid of `count` photos: lines of two
/// and three, the lines of two first.
pub(super) fn line_lengths(count: usize) -> Vec<usize> {
    match count {
        0 => Vec::new(),
        1 => vec![1],
        _ => {
            let pairs = match count % 3 {
                0 => 0,
                1 => 2,
                _ => 1,
            };
            let mut lines = vec![2; pairs];
            lines.extend(std::iter::repeat_n(3, (count - 2 * pairs) / 3));
            lines
        }
    }
}

/// Width and height of each tile on a line of `length` tiles.
pub(super) fn tile_size(length: usize) -> (i32, i32) {
    let length = length.max(1) as i32;
    let width = (GRID_WIDTH - GAP * (length - 1)) / length;
    let height = if length == 1 { 200 } else { width };
    (width, height)
}

/// Add `msg` to the grid above it when it is the next photo of that group.
/// Returns true when the message needs no row of its own.
pub(super) fn take(state: &AppState, msg: &MessageInfo) -> bool {
    let key = key_of(msg);
    // Only the grid drawn directly above can grow; an older grid of the same
    // group stays as it is.
    let owner = {
        let grids = state.image_grids.borrow();
        grids
            .tail
            .as_ref()
            .and_then(|owner| grids.grids.get(owner).map(|grid| (owner, grid)))
            .filter(|(_, grid)| key.as_ref() == Some(&grid.key))
            .map(|(owner, grid)| (owner.clone(), grid.row.clone()))
    };
    let Some((owner, row)) = owner else {
        state.image_grids.borrow_mut().tail = None;
        return false;
    };
    {
        let mut grids = state.image_grids.borrow_mut();
        grids.owners.insert(msg.id.clone(), owner.clone());
        if let Some(grid) = grids.grids.get_mut(&owner) {
            grid.members.insert(place(msg), msg.clone());
        }
    }
    state.message_rows.borrow_mut().insert(msg.id.clone(), row);
    if !msg.mine {
        *state.last_incoming_id.borrow_mut() = Some(msg.id.clone());
    }
    if msg.created_time > 0 {
        state
            .msg_created
            .borrow_mut()
            .insert(msg.id.clone(), msg.created_time);
    }
    redraw(state, &owner);
    true
}

/// Start a grid in `bubble` when `msg` is a photo sent with others.
pub(super) fn start(
    state: &AppState,
    msg: &MessageInfo,
    row: &gtk::Box,
    bubble: &gtk::Box,
) -> bool {
    let Some(key) = key_of(msg) else {
        return false;
    };
    bubble.add_css_class("line-image-grid-bubble");
    {
        let mut grids = state.image_grids.borrow_mut();
        grids.owners.insert(msg.id.clone(), msg.id.clone());
        grids.grids.insert(
            msg.id.clone(),
            Grid {
                key: key.clone(),
                row: row.clone(),
                bubble: bubble.clone(),
                members: BTreeMap::from([(place(msg), msg.clone())]),
                tiles: HashMap::new(),
            },
        );
        grids.tail = Some(msg.id.clone());
    }
    redraw(state, &msg.id);
    true
}

/// Use a newer copy of a photo shown in a grid. Returns false when the photo
/// is not in a grid.
pub(super) fn replace(state: &AppState, msg: &MessageInfo) -> bool {
    let Some(owner) = owner_of(state, &msg.id) else {
        return false;
    };
    if msg.content_type == "UNSENT" {
        return remove(state, &msg.id);
    }
    state
        .reply_messages
        .borrow_mut()
        .insert(msg.id.clone(), msg.clone());
    // The newer copy decides what the viewer opens.
    state.media_msgs.borrow_mut().remove(&msg.id);
    {
        let mut grids = state.image_grids.borrow_mut();
        let Some(grid) = grids.grids.get_mut(&owner) else {
            return false;
        };
        grid.members.retain(|(_, id), _| *id != msg.id);
        grid.members.insert(place(msg), msg.clone());
        grid.tiles.remove(&msg.id);
    }
    redraw(state, &owner);
    true
}

/// Take an unsent photo out of its grid. Returns false when the photo is not
/// in a grid, or was its last photo: its row then shows the usual notice.
pub(super) fn remove(state: &AppState, id: &str) -> bool {
    let Some(owner) = owner_of(state, id) else {
        return false;
    };
    let first = {
        let mut grids = state.image_grids.borrow_mut();
        grids.owners.remove(id);
        grids.failed.remove(id);
        let Some(grid) = grids.grids.get_mut(&owner) else {
            return false;
        };
        grid.members.retain(|(_, member), _| member != id);
        grid.tiles.remove(id);
        grid.members.values().next().map(|m| m.id.clone())
    };
    reactions::forget(state, id);
    state.media_slots.borrow_mut().remove(id);
    state.media_msgs.borrow_mut().remove(id);
    let Some(first) = first else {
        let mut grids = state.image_grids.borrow_mut();
        grids.grids.remove(&owner);
        if grids.tail.as_deref() == Some(owner.as_str()) {
            grids.tail = None;
        }
        return false;
    };
    if id == owner {
        // The row stays with the unsent owner; its read receipt follows the
        // first photo still shown.
        let slot = state.receipt_slots.borrow_mut().remove(id);
        if let Some(slot) = slot {
            state.receipt_slots.borrow_mut().insert(first, slot);
        }
    } else {
        state.message_rows.borrow_mut().remove(id);
    }
    redraw(state, &owner);
    true
}

/// The message whose row shows `id`, when `id` is a photo in a grid.
pub(super) fn owner_of(state: &AppState, id: &str) -> Option<String> {
    state.image_grids.borrow().owners.get(id).cloned()
}

/// `ids` in list order with the other photos of each grid after its owner.
pub(super) fn with_members(state: &AppState, ids: Vec<String>) -> Vec<String> {
    let grids = state.image_grids.borrow();
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        match grids.grids.get(&id) {
            Some(grid) => out.extend(grid.members.values().map(|m| m.id.clone())),
            None => out.push(id),
        }
    }
    out
}

/// Forget grids whose rows were dropped; returns the ids of their photos.
pub(super) fn forget_rows(state: &AppState, rows: &[gtk::Widget]) -> Vec<String> {
    let mut grids = state.image_grids.borrow_mut();
    let gone: Vec<String> = grids
        .grids
        .iter()
        .filter(|(_, grid)| {
            rows.iter()
                .any(|row| row == grid.row.upcast_ref::<gtk::Widget>())
        })
        .map(|(owner, _)| owner.clone())
        .collect();
    let mut ids = Vec::new();
    for owner in gone {
        if let Some(grid) = grids.grids.remove(&owner) {
            if grids.tail.as_deref() == Some(owner.as_str()) {
                grids.tail = None;
            }
            for member in grid.members.values() {
                grids.owners.remove(&member.id);
                grids.failed.remove(&member.id);
                ids.push(member.id.clone());
            }
        }
    }
    ids
}

/// The group of an unsent photo that was sent as part of a group.
fn unsent_key(msg: &MessageInfo) -> Option<GroupKey> {
    let group = msg.image_group.as_ref()?;
    (msg.content_type == "UNSENT" && group.total > 1 && !msg.id.is_empty()).then(|| GroupKey {
        from: msg.from.clone(),
        id: group.id.clone(),
    })
}

/// True when `msg` is an unsent photo of the grid drawn directly above: like
/// an unsend seen live, it leaves no row and the grid can still grow.
pub(super) fn absorbs_unsent(state: &AppState, msg: &MessageInfo) -> bool {
    let Some(key) = unsent_key(msg) else {
        return false;
    };
    let grids = state.image_grids.borrow();
    grids
        .tail
        .as_ref()
        .and_then(|owner| grids.grids.get(owner))
        .is_some_and(|grid| grid.key == key)
}

/// Leave out unsent photos whose group still has a photo in `messages`, so a
/// reloaded chat shows the grid without them, as it looked when they were
/// unsent. A group with every photo unsent keeps its notices.
pub(super) fn drop_unsent_members(messages: &mut Vec<MessageInfo>) {
    let live: HashSet<GroupKey> = messages.iter().filter_map(key_of).collect();
    if live.is_empty() {
        return;
    }
    messages.retain(|msg| unsent_key(msg).is_none_or(|key| !live.contains(&key)));
}

/// Let the next message start fresh, e.g. before older rows are added above.
pub(super) fn end_tail(state: &AppState) {
    state.image_grids.borrow_mut().tail = None;
}

/// The group the next message may join, kept while a row is rebuilt.
pub(super) struct Tail(Option<String>);

pub(super) fn tail(state: &AppState) -> Tail {
    Tail(state.image_grids.borrow().tail.clone())
}

pub(super) fn restore_tail(state: &AppState, tail: Tail) {
    state.image_grids.borrow_mut().tail = tail.0;
}

pub(super) fn clear(state: &AppState) {
    *state.image_grids.borrow_mut() = ImageGrids::default();
}

/// Give a picture added to a tile the tile's size instead of its own.
pub(super) fn fit_picture(slot: &gtk::Box, picture: &gtk::Picture) {
    if slot.has_css_class("line-image-tile-slot") {
        picture.set_size_request(-1, -1);
        picture.set_hexpand(true);
        picture.set_vexpand(true);
        picture.set_content_fit(gtk::ContentFit::Cover);
    }
}

fn redraw(state: &AppState, owner: &str) {
    let (bubble, members) = {
        let grids = state.image_grids.borrow();
        let Some(grid) = grids.grids.get(owner) else {
            return;
        };
        (
            grid.bubble.clone(),
            grid.members.values().cloned().collect::<Vec<_>>(),
        )
    };
    let count = members.len();
    let label = crate::i18n::tf("image_group_count", &[("n", &count.to_string())]);
    bubble.update_property(&[gtk::accessible::Property::Label(&label)]);
    let shown = count.min(MOST_SHOWN);
    let more = count - shown;
    // Built tiles move to the new layout; only photos without one get a tile.
    let mut tiles = {
        let mut grids = state.image_grids.borrow_mut();
        let Some(grid) = grids.grids.get_mut(owner) else {
            return;
        };
        std::mem::take(&mut grid.tiles)
    };
    for tile in tiles.values() {
        if let Some(line) = tile.overlay.parent().and_downcast::<gtk::Box>() {
            line.remove(&tile.overlay);
        }
    }
    while let Some(child) = bubble.first_child() {
        bubble.remove(&child);
    }
    let grid = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(GAP)
        .overflow(gtk::Overflow::Hidden)
        .halign(gtk::Align::Start)
        .css_classes(["line-image-grid"])
        .build();
    let mut members = members.into_iter();
    let mut kept = HashMap::new();
    let lines = line_lengths(shown);
    let last_line = lines.len().saturating_sub(1);
    for (index, length) in lines.into_iter().enumerate() {
        let line = gtk::Box::builder().spacing(GAP).build();
        let (width, height) = tile_size(length);
        for column in 0..length {
            let Some(msg) = members.next() else {
                break;
            };
            let last = index == last_line && column + 1 == length;
            let tile = tiles
                .remove(&msg.id)
                .unwrap_or_else(|| tile(state, &msg, width, height));
            tile.sizer.set_size_request(width, height);
            let extra = if last { more } else { 0 };
            tile.more.set_label(&format!("+{extra}"));
            tile.more.set_visible(extra > 0);
            line.append(&tile.overlay);
            kept.insert(msg.id.clone(), tile);
        }
        grid.append(&line);
    }
    // Photos past the grid still open from the viewer, so keep them known.
    for msg in members {
        state.media_slots.borrow_mut().remove(&msg.id);
        remember(state, &msg);
    }
    if let Some(grid) = state.image_grids.borrow_mut().grids.get_mut(owner) {
        grid.tiles = kept;
    }
    bubble.append(&grid);
    state.message_list.queue_allocate();
}

fn ready_path(state: &AppState, msg: &MessageInfo) -> Option<String> {
    let exists = |path: &String| std::path::Path::new(path).exists();
    let known = state
        .media_msgs
        .borrow()
        .get(&msg.id)
        .and_then(|known| known.image_path.clone());
    msg.image_path
        .clone()
        .filter(exists)
        .or_else(|| known.filter(exists))
        .or_else(|| {
            state
                .media_ready_paths
                .borrow()
                .get(&msg.id)
                .cloned()
                .filter(exists)
        })
}

fn tile(state: &AppState, msg: &MessageInfo, width: i32, height: i32) -> Tile {
    // Reactions and paths may have changed since the photo joined the grid.
    let msg = state
        .reply_messages
        .borrow()
        .get(&msg.id)
        .filter(|current| current.content_type != "UNSENT")
        .cloned()
        .unwrap_or_else(|| msg.clone());
    let msg = &msg;
    // The overlay is as large as the sizer; the picture on top never changes that.
    let sizer = gtk::Box::builder()
        .width_request(width)
        .height_request(height)
        .build();
    let overlay = gtk::Overlay::builder()
        .child(&sizer)
        .overflow(gtk::Overflow::Hidden)
        .css_classes(["line-image-tile"])
        .build();
    let slot = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["line-image-tile-slot"])
        .build();
    let failed = state.image_grids.borrow().failed.contains(&msg.id);
    match ready_path(state, msg).filter(|_| !failed) {
        Some(path) => {
            let picture = make_media_picture_placeholder(false);
            fit_picture(&slot, &picture);
            let animate = state.config.borrow().animations;
            attach_texture_async_anim(picture.clone(), path, 2 * width.max(height), animate);
            wire_media_open_click(state, &picture, msg, "image");
            picture.set_tooltip_text(Some(&crate::i18n::t("media_open_image")));
            slot.append(&picture);
        }
        None => {
            let placeholder = gtk::Label::builder()
                .label(crate::i18n::t(if failed {
                    "image_unavailable"
                } else {
                    "loading_image"
                }))
                .wrap(true)
                .justify(gtk::Justification::Center)
                .vexpand(true)
                .css_classes(if failed {
                    ["dim-label", "caption", "line-media-failed"]
                } else {
                    ["dim-label", "caption", "line-media-placeholder"]
                })
                .build();
            // A click opens the viewer, which downloads the photo. The label
            // goes when the picture arrives, and the click with it.
            wire_media_open_click_widget(state, placeholder.upcast_ref(), msg);
            slot.append(&placeholder);
        }
    }
    overlay.add_overlay(&slot);
    replies::wire_context(&slot, msg);
    let reactions = reactions::strip(state, msg, &slot);
    reactions.set_halign(gtk::Align::Start);
    reactions.set_valign(gtk::Align::End);
    reactions.add_css_class("line-image-tile-reactions");
    overlay.add_overlay(&reactions);
    let more = gtk::Label::builder()
        .can_target(false)
        .visible(false)
        .css_classes(["line-image-tile-more"])
        .build();
    overlay.add_overlay(&more);
    state.media_slots.borrow_mut().insert(msg.id.clone(), slot);
    remember(state, msg);
    Tile {
        overlay,
        sizer,
        more,
    }
}

/// Note that a photo in a grid could not be downloaded, so its tile keeps
/// saying so when the grid is drawn again.
pub(super) fn mark_failed(state: &AppState, id: &str) {
    let mut grids = state.image_grids.borrow_mut();
    if grids.owners.contains_key(id) {
        grids.failed.insert(id.to_string());
    }
}

/// A photo in a grid arrived after all; forget an earlier failure.
pub(super) fn mark_ready(state: &AppState, id: &str) {
    state.image_grids.borrow_mut().failed.remove(id);
}

/// Keep what the viewer knows of a photo, including paths that arrived after
/// the photo was added to the grid.
fn remember(state: &AppState, msg: &MessageInfo) {
    state
        .media_msgs
        .borrow_mut()
        .entry(msg.id.clone())
        .or_insert_with(|| msg.clone());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(id: &str, from: &str, group: Option<(&str, u32, u32)>) -> MessageInfo {
        let mut msg: MessageInfo = serde_json::from_value(serde_json::json!({
            "id": id, "from": from, "contentType": "IMAGE"
        }))
        .unwrap();
        msg.image_group = group.map(|(id, seq, total)| ImageGroup {
            id: id.into(),
            seq,
            total,
        });
        msg
    }

    #[test]
    fn grids_use_lines_of_two_and_three() {
        assert_eq!(line_lengths(0), Vec::<usize>::new());
        assert_eq!(line_lengths(1), vec![1]);
        assert_eq!(line_lengths(2), vec![2]);
        assert_eq!(line_lengths(3), vec![3]);
        assert_eq!(line_lengths(4), vec![2, 2]);
        assert_eq!(line_lengths(5), vec![2, 3]);
        assert_eq!(line_lengths(6), vec![3, 3]);
        assert_eq!(line_lengths(7), vec![2, 2, 3]);
        assert_eq!(line_lengths(8), vec![2, 3, 3]);
        assert_eq!(line_lengths(9), vec![3, 3, 3]);
        for count in 1..=40 {
            assert_eq!(line_lengths(count).iter().sum::<usize>(), count);
        }
    }

    #[test]
    fn every_line_is_as_wide_as_the_grid() {
        for length in 1..=3 {
            let (width, _) = tile_size(length);
            let used = width * length as i32 + GAP * (length as i32 - 1);
            assert!(GRID_WIDTH - used < length as i32, "{length}: {used}");
        }
    }

    #[test]
    fn only_plain_received_photos_of_a_real_group_join_a_grid() {
        let grouped = photo("10", "u1", Some(("g", 1, 3)));
        assert!(key_of(&grouped).is_some());
        assert!(key_of(&photo("11", "u1", None)).is_none());
        assert!(key_of(&photo("12", "u1", Some(("g", 1, 1)))).is_none());
        let mut video = grouped.clone();
        video.content_type = "VIDEO".into();
        assert!(key_of(&video).is_none());
        let mut pending = grouped.clone();
        pending.id = "pending-1".into();
        assert!(key_of(&pending).is_none());
        let mut failed = grouped.clone();
        failed.decryption_failed = true;
        assert!(key_of(&failed).is_none());
    }

    #[test]
    fn the_same_group_tag_from_another_sender_is_another_group() {
        let a = key_of(&photo("1", "u1", Some(("g", 1, 2)))).unwrap();
        let b = key_of(&photo("2", "u2", Some(("g", 2, 2)))).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn photos_sort_by_their_place_in_the_group() {
        let mut members = BTreeMap::new();
        for (id, seq) in [("30", 3), ("10", 1), ("20", 2)] {
            let msg = photo(id, "u1", Some(("g", seq, 3)));
            members.insert(place(&msg), msg);
        }
        let ids: Vec<_> = members.values().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["10", "20", "30"]);
    }

    #[test]
    fn unsent_photos_leave_a_group_that_still_has_photos() {
        let unsent = |id: &str, seq| {
            let mut msg = photo(id, "u1", Some(("g", seq, 3)));
            msg.content_type = "UNSENT".into();
            msg
        };
        let mut list = vec![
            unsent("1", 1),
            photo("2", "u1", Some(("g", 2, 3))),
            unsent("3", 3),
        ];
        drop_unsent_members(&mut list);
        assert_eq!(
            list.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["2"]
        );
        // Every photo unsent: the notices stay.
        let mut gone = vec![unsent("1", 1), unsent("3", 3)];
        drop_unsent_members(&mut gone);
        assert_eq!(gone.len(), 2);
        // Another sender's unsent photo with the same tag is not part of it.
        let mut other = unsent("4", 1);
        other.from = "u2".into();
        let mut mixed = vec![other, photo("5", "u1", Some(("g", 2, 3)))];
        drop_unsent_members(&mut mixed);
        assert_eq!(mixed.len(), 2);
    }

    /// A made-up photo: a sky gradient, a hill and a sun, in a few palettes.
    fn fixture_photo(path: &std::path::Path, palette: usize) {
        let (width, height) = (480usize, 360usize);
        let skies = [
            ([255, 183, 120], [120, 170, 230]),
            ([130, 200, 255], [30, 90, 170]),
            ([255, 220, 160], [240, 120, 110]),
            ([170, 230, 210], [40, 130, 140]),
            ([210, 190, 255], [90, 70, 160]),
            ([255, 240, 200], [150, 200, 120]),
        ];
        let hills = [
            [70, 140, 80],
            [40, 90, 60],
            [120, 80, 60],
            [60, 110, 130],
            [90, 60, 120],
            [110, 150, 70],
        ];
        let (top, bottom) = skies[palette % skies.len()];
        let hill = hills[palette % hills.len()];
        let sun = (
            width as f64 * (0.25 + 0.1 * (palette % 5) as f64),
            height as f64 * 0.3,
        );
        let mut data = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            for x in 0..width {
                let t = y as f64 / height as f64;
                let ridge =
                    height as f64 * (0.62 + 0.08 * ((x as f64 / 70.0 + palette as f64).sin()));
                let in_sun =
                    ((x as f64 - sun.0).powi(2) + (y as f64 - sun.1).powi(2)).sqrt() < 38.0;
                let pixel = if y as f64 > ridge {
                    hill
                } else if in_sun {
                    [255, 245, 200]
                } else {
                    [0, 1, 2].map(|i| (top[i] as f64 * (1.0 - t) + bottom[i] as f64 * t) as u8)
                };
                data.extend_from_slice(&pixel);
            }
        }
        let pixbuf = Pixbuf::from_bytes(
            &glib::Bytes::from_owned(data),
            gdk_pixbuf::Colorspace::Rgb,
            false,
            8,
            width as i32,
            height as i32,
            width as i32 * 3,
        );
        pixbuf.savev(path, "png", &[]).unwrap();
    }

    fn tiles(widget: &gtk::Widget) -> usize {
        let mut count = usize::from(widget.has_css_class("line-image-tile"));
        let mut child = widget.first_child();
        while let Some(current) = child {
            count += tiles(&current);
            child = current.next_sibling();
        }
        count
    }

    #[test]
    #[ignore = "requires a desktop display and isolated XDG directories; uses a fixture sidecar"]
    fn fixture_photos_sent_together_share_one_grid() {
        use crate::ui::history::integration_tests::{fixture_state, settle};
        fn screenshot(window: &impl IsA<gtk::Widget>, path: &std::path::Path) {
            let widget = window.as_ref();
            let paintable = gtk::WidgetPaintable::new(Some(widget));
            let snapshot = gtk::Snapshot::new();
            paintable.snapshot(&snapshot, widget.width() as f64, widget.height() as f64);
            let renderer = gtk::gsk::CairoRenderer::new();
            renderer.realize(None::<&gtk::gdk::Surface>).unwrap();
            let texture = renderer.render_texture(snapshot.to_node().unwrap(), None);
            texture.save_to_png(path).unwrap();
            renderer.unrealize();
        }
        let (state, root) = fixture_state("image-grid");
        *state.session_ready.borrow_mut() = true;
        let group: ChatInfo = serde_json::from_value(serde_json::json!({
            "mid": "c-trip", "name": "Đà Lạt cuối tuần", "kind": "group",
            "preview": "Ảnh đẹp quá!",
        }))
        .unwrap();
        apply_chats(&state, vec![group.clone()], false);
        state
            .sender_names
            .borrow_mut()
            .insert("u-friend".into(), "Minh Anh".into());
        open_chat(&state, &group);
        let photos = root.join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        let start = 1766732400000_i64; // 2025-12-26 14:00 in Asia/Ho_Chi_Minh
        let text = |id: u64, from: &str, body: &str, at: i64| {
            serde_json::json!({
                "id": id.to_string(), "from": from, "to": group.mid, "text": body,
                "createdTime": start + at * 1000, "mine": from == "u-fixture",
                "contentType": "NONE",
            })
        };
        let photo_message = |id: u64, from: &str, gid: &str, seq: u32, total: u32, at: i64| {
            let path = photos.join(format!("{id}.png"));
            fixture_photo(&path, id as usize);
            serde_json::json!({
                "id": id.to_string(), "from": from, "to": group.mid, "text": "[Image]",
                "createdTime": start + at * 1000, "mine": from == "u-fixture",
                "contentType": "IMAGE", "imagePath": path,
                "imageGroup": {"id": gid, "seq": seq, "total": total},
            })
        };
        let mut list = vec![text(1001, "u-friend", "Ảnh chuyến đi Đà Lạt nè 📷", 0)];
        // Delivered out of order: the grid still follows the place in the set.
        for seq in [1, 3, 2, 4, 5] {
            list.push(photo_message(
                1001 + u64::from(seq),
                "u-friend",
                "g-friend",
                seq,
                5,
                10,
            ));
        }
        list.push(text(1010, "u-fixture", "Đẹp quá! Mình cũng có mấy tấm", 60));
        for seq in 1..=4 {
            list.push(photo_message(
                1010 + u64::from(seq),
                "u-fixture",
                "g-mine",
                seq,
                4,
                70,
            ));
        }
        let messages: Vec<MessageInfo> = list
            .into_iter()
            .map(|value| serde_json::from_value(value).unwrap())
            .collect();
        state.window.set_default_size(1240, 1000);
        state.stack.set_visible_child_name("shell");
        state.window.present();
        apply_messages(&state, messages);
        for _ in 0..8 {
            settle();
        }

        let row = state.message_rows.borrow()["1002"].clone();
        for id in ["1003", "1004", "1005", "1006"] {
            assert_eq!(state.message_rows.borrow()[id], row);
            assert_eq!(owner_of(&state, id).as_deref(), Some("1002"));
        }
        assert_eq!(tiles(row.upcast_ref()), 5);
        let mine = state.message_rows.borrow()["1011"].clone();
        assert_ne!(mine, row);
        assert_eq!(tiles(mine.upcast_ref()), 4);
        // One row per set, plus the two texts.
        assert_eq!(state.message_list.message_count(), 4);
        let order = with_members(&state, state.message_list.message_ids());
        assert_eq!(
            order,
            [
                "1001", "1002", "1003", "1004", "1005", "1006", "1010", "1011", "1012", "1013",
                "1014"
            ]
        );
        for id in &order[1..6] {
            assert!(state.media_slots.borrow().contains_key(id));
        }

        let pictures =
            std::env::var_os("LINE_GTK_IMAGE_GRID_SCREENSHOTS").map(std::path::PathBuf::from);
        let capture = |name: &str| {
            if let Some(directory) = &pictures {
                std::fs::create_dir_all(directory).unwrap();
                settle();
                screenshot(&state.window, &directory.join(format!("{name}.png")));
            }
        };
        state.message_list.scroll_to_end();
        settle();
        capture("image-grid");
        if pictures.is_some() {
            let style = libadwaita::StyleManager::default();
            style.set_color_scheme(libadwaita::ColorScheme::ForceDark);
            settle();
            capture("image-grid-dark");
            style.set_color_scheme(libadwaita::ColorScheme::Default);
        }

        // Unsending one photo takes it out; the set keeps its row.
        unsend::apply(&state, "u-fixture", &group.mid, "1004");
        settle();
        assert_eq!(tiles(row.upcast_ref()), 4);
        assert!(owner_of(&state, "1004").is_none());
        assert_eq!(state.message_rows.borrow()["1002"], row);

        // A large set shows nine tiles and counts the rest.
        let mut big = Vec::new();
        for seq in 1..=12 {
            let value = photo_message(1100 + u64::from(seq), "u-friend", "g-big", seq, 12, 120);
            big.push(serde_json::from_value::<MessageInfo>(value).unwrap());
        }
        for message in &big {
            append_message(&state, message, true);
            note_appended(&state, message);
        }
        for _ in 0..6 {
            settle();
        }
        let big_row = state.message_rows.borrow()["1101"].clone();
        assert_eq!(tiles(big_row.upcast_ref()), 9);
        let mut more = false;
        let mut stack = vec![big_row.clone().upcast::<gtk::Widget>()];
        while let Some(widget) = stack.pop() {
            if let Some(label) = widget.downcast_ref::<gtk::Label>()
                && label.text() == "+3"
            {
                more = true;
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                child = current.next_sibling();
                stack.push(current);
            }
        }
        assert!(more);
        state.message_list.scroll_to_end();
        settle();
        capture("image-grid-more");

        let chips = |row: &gtk::Box| {
            let mut count = 0;
            let mut stack = vec![row.clone().upcast::<gtk::Widget>()];
            while let Some(widget) = stack.pop() {
                count += usize::from(widget.has_css_class("line-reaction-chip"));
                let mut child = widget.first_child();
                while let Some(current) = child {
                    child = current.next_sibling();
                    stack.push(current);
                }
            }
            count
        };
        let append = |values: Vec<serde_json::Value>| {
            for value in values {
                let message: MessageInfo = serde_json::from_value(value).unwrap();
                append_message(&state, &message, true);
                note_appended(&state, &message);
            }
            for _ in 0..4 {
                settle();
            }
        };

        // A reaction on a photo stays when the grid is drawn again, and the
        // photos already drawn keep their tiles.
        let reaction: crate::protocol::MessageReaction = serde_json::from_value(
            serde_json::json!({"from": "u-friend", "at": 1, "kind": "NICE"}),
        )
        .unwrap();
        reactions::apply(
            &state,
            "u-fixture",
            &group.mid,
            "1003",
            "u-friend",
            Some(reaction),
        );
        settle();
        assert_eq!(chips(&row), 1);
        let slot = state.media_slots.borrow()["1003"].clone();
        unsend::apply(&state, "u-fixture", &group.mid, "1005");
        settle();
        assert_eq!(tiles(row.upcast_ref()), 3);
        assert_eq!(chips(&row), 1);
        assert_eq!(state.media_slots.borrow()["1003"], slot);

        // Unsending the photo that owns the row keeps the grid and its receipt.
        let had_receipt = state.receipt_slots.borrow().contains_key("1011");
        unsend::apply(&state, "u-fixture", &group.mid, "1011");
        settle();
        assert_eq!(tiles(mine.upcast_ref()), 3);
        assert_eq!(owner_of(&state, "1012").as_deref(), Some("1011"));
        assert_eq!(state.message_rows.borrow()["1012"], mine);
        if had_receipt {
            assert!(state.receipt_slots.borrow().contains_key("1012"));
        }

        // A message between photos of one group splits it, and the later
        // photos only join the grid right above them.
        append(vec![
            photo_message(2201, "u-friend", "g-split", 1, 4, 200),
            photo_message(2202, "u-friend", "g-split", 2, 4, 200),
            text(2210, "u-fixture", "Chờ chút", 201),
            photo_message(2203, "u-friend", "g-split", 3, 4, 202),
            photo_message(2204, "u-friend", "g-split", 4, 4, 202),
        ]);
        let first = state.message_rows.borrow()["2201"].clone();
        let second = state.message_rows.borrow()["2203"].clone();
        assert_ne!(first, second);
        assert_eq!(tiles(first.upcast_ref()), 2);
        assert_eq!(tiles(second.upcast_ref()), 2);
        assert_eq!(owner_of(&state, "2204").as_deref(), Some("2203"));

        // The new-messages marker ends a grid too.
        append(vec![photo_message(2301, "u-friend", "g-marker", 1, 2, 300)]);
        ensure_new_message_separator(&state);
        append(vec![photo_message(2302, "u-friend", "g-marker", 2, 2, 300)]);
        assert_eq!(owner_of(&state, "2302").as_deref(), Some("2302"));
        dismiss_new_marker(&state);

        // A reloaded chat draws unsent photos of a group the way an unsend
        // seen live left it: no row of their own, one grid for the rest.
        let unsent = |id: u64, gid: &str, seq: u32, total: u32| {
            serde_json::json!({
                "id": id.to_string(), "from": "u-friend", "to": group.mid, "text": "",
                "createdTime": start + 400_000, "mine": false, "contentType": "UNSENT",
                "imageGroup": {"id": gid, "seq": seq, "total": total},
            })
        };
        let reload: Vec<MessageInfo> = vec![
            text(3301, "u-fixture", "Xem lại", 390),
            photo_message(3302, "u-friend", "g-reload", 1, 3, 400),
            unsent(3303, "g-reload", 2, 3),
            photo_message(3304, "u-friend", "g-reload", 3, 3, 400),
            unsent(3402, "g-head", 1, 3),
            photo_message(3403, "u-friend", "g-head", 2, 3, 401),
            photo_message(3404, "u-friend", "g-head", 3, 3, 401),
        ]
        .into_iter()
        .map(|value| serde_json::from_value(value).unwrap())
        .collect();
        apply_messages(&state, reload);
        for _ in 0..8 {
            settle();
        }
        assert_eq!(state.message_list.message_count(), 3);
        assert_eq!(owner_of(&state, "3304").as_deref(), Some("3302"));
        assert_eq!(owner_of(&state, "3404").as_deref(), Some("3403"));
        assert!(!state.message_rows.borrow().contains_key("3303"));
        assert!(!state.message_rows.borrow().contains_key("3402"));

        state.window.destroy();
        let _ = state.sidecar.request("fixture_exit", None);
    }
}
