//! A table of rows to select, with a context menu and maybe a checkbox each:
//! the queue, the documents of the library, the results of the catalogue.

use std::borrow::Cow;
use std::collections::BTreeSet;

use egui::{Modifiers, Ui};
use egui_extras::{Column, TableBuilder};

const ROW_HEIGHT: f32 = 21.0;

/// The rows selected, by a key that stays when the list changes.
#[derive(Debug)]
pub struct Selection<K> {
    rows: BTreeSet<K>,
    /// Where a selection with Shift starts.
    anchor: Option<K>,
    /// The one clicked last.
    current: Option<K>,
}

impl<K> Default for Selection<K> {
    fn default() -> Self {
        Selection {
            rows: BTreeSet::new(),
            anchor: None,
            current: None,
        }
    }
}

impl<K: Ord + Clone> Selection<K> {
    /// Forgets everything: the rows are others.
    pub fn clear(&mut self) {
        *self = Selection::default();
    }

    /// The row clicked last.
    pub fn current(&self) -> Option<&K> {
        self.current.as_ref()
    }

    /// The rows from the anchor to `row`, if there is an anchor in the list.
    fn range<'a>(&self, keys: &'a [K], row: usize) -> Option<&'a [K]> {
        let anchor = self.anchor.as_ref()?;
        let anchor = keys.iter().position(|key| key == anchor)?;
        Some(&keys[anchor.min(row)..=anchor.max(row)])
    }

    /// A click: alone, with Shift up to there, with Ctrl one more or less.
    fn click(&mut self, keys: &[K], row: usize, modifiers: Modifiers) {
        self.current = Some(keys[row].clone());
        if modifiers.shift
            && let Some(range) = self.range(keys, row)
        {
            if !modifiers.command {
                self.rows.clear();
            }
            self.rows.extend(range.iter().cloned());
            return;
        }
        let key = &keys[row];
        self.anchor = Some(key.clone());
        if !modifiers.command {
            self.rows = [key.clone()].into();
        } else if !self.rows.remove(key) {
            self.rows.insert(key.clone());
        }
    }

    /// Selects a row or not, and with Shift those up to there too.
    fn tick(&mut self, keys: &[K], row: usize, shift: bool, on: bool) {
        let one = std::slice::from_ref(&keys[row]);
        let range = self.range(keys, row).filter(|_| shift).unwrap_or(one);
        for key in range {
            if on {
                self.rows.insert(key.clone());
            } else {
                self.rows.remove(key);
            }
        }
        self.anchor = Some(keys[row].clone());
    }

    /// What an action on a row is about: the selection if it is in it, else
    /// the row alone.
    fn around(&self, keys: &[K], row: usize) -> Vec<K> {
        if self.rows.contains(&keys[row]) {
            let selected = keys.iter().filter(|key| self.rows.contains(key));
            selected.cloned().collect()
        } else {
            vec![keys[row].clone()]
        }
    }
}

/// The checkbox of a row that means something else than being selected.
#[derive(Debug, Clone, Copy)]
pub struct Tick<'a> {
    /// It is ticked.
    pub on: bool,
    /// The user can change it.
    pub enabled: bool,
    /// Said when it is pointed at, if not empty.
    pub why: &'a str,
}

/// What the rows of a list show.
pub struct List<'a, K> {
    /// The rows, in order.
    pub keys: &'a [K],
    /// The titles of the columns and their sizes.
    pub columns: Vec<(Cow<'a, str>, Column)>,
    /// The rows have a checkbox.
    pub checkboxes: bool,
    /// What the checkbox of a row is about. Without it, it selects the row.
    pub ticks: Option<&'a dyn Fn(usize) -> Tick<'a>>,
    /// Said of the checkbox above the others.
    pub all: Cow<'a, str>,
}

/// What the user did.
#[derive(Debug)]
pub struct Done<K> {
    /// The row clicked, with any button.
    pub clicked: Option<K>,
    /// The rows ticked or not, when the checkboxes do not select.
    pub ticked: Option<(Vec<K>, bool)>,
    /// The row clicked twice.
    pub double_clicked: Option<K>,
}

impl<K: Ord + Clone> List<'_, K> {
    /// Draws the list. `cell` draws a column of a row; `menu` is the context
    /// menu of some rows.
    pub fn show(
        self,
        ui: &mut Ui,
        selection: &mut Selection<K>,
        mut cell: impl FnMut(&mut Ui, usize, usize),
        mut menu: impl FnMut(&mut Ui, &[K]),
    ) -> Done<K> {
        let List {
            keys,
            columns,
            checkboxes,
            ticks,
            all,
        } = self;
        let mut done = Done {
            clicked: None,
            ticked: None,
            double_clicked: None,
        };
        // Otherwise clicks on the text select it and not the row.
        ui.style_mut().interaction.selectable_labels = false;
        // Else the checkboxes are higher than the rows, and not in their middle.
        ui.spacing_mut().interact_size.y = ROW_HEIGHT;
        let modifiers = ui.input(|i| i.modifiers);
        // Another list may be behind.
        if ui.rect_contains_pointer(ui.max_rect())
            && ui.memory(|m| m.focused().is_none())
            && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, egui::Key::A))
        {
            selection.rows = keys.iter().cloned().collect();
        }
        let tick = |selection: &Selection<K>, row: usize| match ticks {
            Some(ticks) => ticks(row),
            None => Tick {
                on: selection.rows.contains(&keys[row]),
                enabled: true,
                why: "",
            },
        };
        let mut table = TableBuilder::new(ui)
            .striped(true)
            .sense(egui::Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center));
        if checkboxes {
            table = table.column(Column::exact(20.0));
        }
        for (_, column) in &columns {
            table = table.column(*column);
        }
        table
            .header(ROW_HEIGHT, |mut header| {
                if checkboxes {
                    header.col(|ui| {
                        let can_change: Vec<(usize, bool)> = (0..keys.len())
                            .map(|row| (row, tick(selection, row)))
                            .filter(|(_, tick)| tick.enabled)
                            .map(|(row, tick)| (row, tick.on))
                            .collect();
                        let on = can_change.iter().filter(|(_, on)| *on).count();
                        let mut every = on > 0 && on == can_change.len();
                        let some = on > 0 && !every;
                        let checkbox = egui::Checkbox::without_text(&mut every).indeterminate(some);
                        let checkbox = ui
                            .add_enabled(!can_change.is_empty(), checkbox)
                            .on_hover_text(all);
                        if checkbox.changed() {
                            let rows = can_change.iter().map(|(row, _)| keys[*row].clone());
                            match ticks {
                                Some(_) => done.ticked = Some((rows.collect(), every)),
                                None if every => selection.rows = rows.collect(),
                                None => selection.rows.clear(),
                            }
                        }
                    });
                }
                for (title, _) in &columns {
                    header.col(|ui| {
                        ui.strong(&**title);
                    });
                }
            })
            .body(|body| {
                body.rows(ROW_HEIGHT, keys.len(), |mut row| {
                    let i = row.index();
                    row.set_selected(selection.rows.contains(&keys[i]));
                    if checkboxes {
                        row.col(|ui| {
                            let Tick {
                                mut on,
                                enabled,
                                why,
                            } = tick(selection, i);
                            let checkbox = egui::Checkbox::without_text(&mut on);
                            let mut checkbox = ui.add_enabled(enabled, checkbox);
                            if !why.is_empty() {
                                checkbox = checkbox.on_disabled_hover_text(why);
                            }
                            if !checkbox.changed() {
                                return;
                            }
                            if ticks.is_none() {
                                selection.tick(keys, i, modifiers.shift, on);
                                return;
                            }
                            let range = selection.range(keys, i).filter(|_| modifiers.shift);
                            let rows = range.map(<[K]>::to_vec);
                            let rows = rows.unwrap_or_else(|| selection.around(keys, i));
                            selection.anchor = Some(keys[i].clone());
                            done.ticked = Some((rows, on));
                        });
                    }
                    for column in 0..columns.len() {
                        row.col(|ui| cell(ui, i, column));
                    }
                    let response = row.response();
                    if response.clicked() {
                        selection.click(keys, i, modifiers);
                    }
                    if response.secondary_clicked() && !selection.rows.contains(&keys[i]) {
                        selection.click(keys, i, Modifiers::NONE);
                    }
                    if response.clicked() || response.secondary_clicked() {
                        done.clicked = Some(keys[i].clone());
                    }
                    if response.double_clicked() {
                        done.double_clicked = Some(keys[i].clone());
                    }
                    response.context_menu(|ui| menu(ui, &selection.around(keys, i)));
                });
            });
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: [usize; 9] = [0, 1, 2, 3, 4, 5, 6, 7, 8];

    fn rows(selection: &Selection<usize>) -> Vec<usize> {
        selection.rows.iter().copied().collect()
    }

    #[test]
    fn selects_rows() {
        let mut s = Selection::default();
        s.click(&KEYS, 2, Modifiers::SHIFT);
        assert_eq!(rows(&s), [2], "nothing to start from");
        s.click(&KEYS, 5, Modifiers::SHIFT);
        assert_eq!(rows(&s), [2, 3, 4, 5]);
        s.click(&KEYS, 1, Modifiers::SHIFT);
        assert_eq!(rows(&s), [1, 2], "from the same row");
        s.click(&KEYS, 7, Modifiers::COMMAND);
        s.click(&KEYS, 1, Modifiers::COMMAND);
        assert_eq!(rows(&s), [2, 7]);
        assert_eq!(s.around(&KEYS, 7), [2, 7]);
        assert_eq!(s.around(&KEYS, 4), [4]);
        assert_eq!(s.around(&[5, 7], 1), [7], "the other one is gone");
        s.click(&KEYS, 3, Modifiers::NONE);
        assert_eq!(rows(&s), [3]);
    }

    #[test]
    fn ticks_rows() {
        let mut s = Selection::default();
        s.tick(&KEYS, 2, false, true);
        s.tick(&KEYS, 5, true, true);
        assert_eq!(rows(&s), [2, 3, 4, 5]);
        s.tick(&KEYS, 3, false, false);
        assert_eq!(rows(&s), [2, 4, 5], "that one only");
        s.click(&KEYS, 8, Modifiers::SHIFT);
        assert_eq!(rows(&s), [3, 4, 5, 6, 7, 8]);
    }
}
