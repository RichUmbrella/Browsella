// SPDX-License-Identifier: GPL-3.0-or-later
//! Tab groups: named, coloured runs of neighbouring tabs. Pinned tabs never join one.
use super::*;
use session::{TabGroup, GROUP_COLORS};

impl Shell {
    fn tab_id(&self, index: usize) -> Option<i32> { self.tabs.get(index)?.browser().map(|b| b.identifier()) }
    pub(super) fn group_of_index(&self, index: usize) -> Option<u32> { self.tab_group.get(&self.tab_id(index)?).copied() }

    /// Starts a group holding `id`, coloured with the first colour not in use.
    pub(super) fn new_group(&mut self, id: i32) -> Option<u32> {
        if self.pinned.contains(&id) || self.groups.len() >= 64 { return None; }
        let gid = self.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;
        let color = GROUP_COLORS.iter().find(|c| !self.groups.iter().any(|g| g.color == **c)).unwrap_or(&GROUP_COLORS[0]);
        self.groups.push(TabGroup { id: gid, name: String::new(), color: (*color).into(), collapsed: false });
        self.set_group(id, Some(gid));
        Some(gid)
    }

    /// Puts tab `id` in `group` (None: out of any group) and keeps each group's tabs together.
    pub(super) fn set_group(&mut self, id: i32, group: Option<u32>) {
        let group = group.filter(|g| !self.pinned.contains(&id) && self.groups.iter().any(|x| x.id == *g));
        match group {
            Some(g) => {
                self.tab_group.insert(id, g);
                // Join next to the group's last tab (unless already there).
                let last = (0..self.tabs.len()).rev().find(|&i| self.group_of_index(i) == Some(g) && self.tab_id(i) != Some(id));
                if let (Some(last), Some(from)) = (last, find_after(&self.tabs, id)) {
                    let to = if from > last { last + 1 } else { last };
                    self.move_tab(from, to);
                }
            }
            None => {
                self.tab_group.remove(&id);
                // Leave the run: step past the group's remaining tabs.
                if let Some(from) = find_after(&self.tabs, id) {
                    let here = |i: &usize| self.workspace_at(*i) == self.workspace_at(from);
                    let left = (0..from).rev().find(here).and_then(|i| self.group_of_index(i));
                    let end = left.and_then(|g| (from + 1..self.tabs.len()).filter(here).take_while(|&i| self.group_of_index(i) == Some(g)).last());
                    if let Some(end) = end { self.move_tab(from, end); }
                }
            }
        }
        self.tabs_dirty.set(true);
        self.prune_groups();
    }

    /// After a drag: a tab dropped inside a group joins it; one dragged away from its group leaves it.
    pub(super) fn regroup_moved(&mut self, id: i32) {
        let Some(at) = find_after(&self.tabs, id) else { return };
        // Its neighbours in its own workspace: tabs of others may sit between, unseen.
        let here = |i: &usize| self.workspace_at(*i) == self.workspace_at(at);
        let left = (0..at).rev().find(here).and_then(|i| self.group_of_index(i));
        let right = (at + 1..self.tabs.len()).find(here).and_then(|i| self.group_of_index(i));
        let own = self.tab_group.get(&id).copied();
        if left.is_some() && left == right { self.tab_group.insert(id, left.unwrap()); }
        // A group of one has nothing to leave: it moves with its tab.
        else if own.is_some() && left != own && right != own && self.tab_group.values().filter(|g| Some(**g) == own).count() > 1 { self.tab_group.remove(&id); }
        else { return; }
        self.tabs_dirty.set(true);
        self.prune_groups();
    }

    /// Moves a whole group onto the tab now at `target`: before it when moving left, after it when
    /// moving right. A target inside another group means before or after that whole group.
    pub(super) fn move_group(&mut self, group: u32, target: usize) {
        let members: Vec<i32> = (0..self.tabs.len()).filter(|&i| self.group_of_index(i) == Some(group)).filter_map(|i| self.tab_id(i)).collect();
        let Some(first) = members.first().and_then(|id| find_after(&self.tabs, *id)) else { return };
        let target = target.min(self.tabs.len() - 1);
        if (first..first + members.len()).contains(&target) { return; }
        let right = target > first;
        let mut edge = target;
        if let Some(other) = self.group_of_index(target) {
            while right && self.group_of_index(edge + 1) == Some(other) { edge += 1; }
            while !right && edge > 0 && self.group_of_index(edge - 1) == Some(other) { edge -= 1; }
        }
        let start = edge.max(self.pinned_count());
        for (offset, id) in members.iter().enumerate() {
            if let Some(from) = find_after(&self.tabs, *id) { self.move_tab(from, member_target(right, edge, start, offset)); }
        }
    }

    pub(super) fn update_group(&mut self, group: u32, name: Option<String>, color: Option<String>, collapsed: Option<bool>) -> Option<()> {
        let g = self.groups.iter_mut().find(|g| g.id == group)?;
        if let Some(name) = name { g.name = name.trim().chars().take(40).collect(); }
        if let Some(color) = color.filter(|c| GROUP_COLORS.contains(&c.as_str())) { g.color = color; }
        if let Some(collapsed) = collapsed { g.collapsed = collapsed; }
        self.tabs_dirty.set(true);
        Some(())
    }

    pub(super) fn ungroup(&mut self, group: u32) {
        self.tab_group.retain(|_, g| *g != group);
        self.tabs_dirty.set(true);
        self.prune_groups();
    }

    /// Groups with no tabs left disappear.
    pub(super) fn prune_groups(&mut self) {
        let live: std::collections::BTreeSet<i32> = self.tabs.iter().filter_map(|t| t.browser()).map(|b| b.identifier()).collect();
        let before = (self.tab_group.len(), self.groups.len());
        self.tab_group.retain(|id, _| live.contains(id));
        let used: std::collections::BTreeSet<u32> = self.tab_group.values().copied().collect();
        self.groups.retain(|g| used.contains(&g.id));
        if before != (self.tab_group.len(), self.groups.len()) { self.tabs_dirty.set(true); }
    }
}

/// Where a group's member number `offset` goes. Moving right, each one leaves its place and lands
/// on `edge`, which pushes those before it left; moving left, they line up from `start`.
fn member_target(right: bool, edge: usize, start: usize, offset: usize) -> usize { if right { edge } else { start + offset } }

#[cfg(test)]
mod tests {
    #[test]
    fn a_moved_group_stays_together() {
        let moved = |tabs: &str, right: bool, edge: usize| {
            let mut tabs: Vec<char> = tabs.chars().collect();
            for (offset, member) in ['a', 'b'].into_iter().enumerate() {
                let from = tabs.iter().position(|t| *t == member).unwrap();
                let tab = tabs.remove(from);
                tabs.insert(super::member_target(right, edge, edge, offset), tab);
            }
            tabs.into_iter().collect::<String>()
        };
        assert_eq!(moved("abx", true, 2), "xab");
        assert_eq!(moved("abxy", true, 3), "xyab");
        assert_eq!(moved("xyab", false, 1), "xaby");
    }
}
