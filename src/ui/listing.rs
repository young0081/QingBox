use super::{ArchivePage, art::*, theme::colors};
use eframe::egui::{
    Align2, CursorIcon, Id, Rect, RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};
use std::{cmp::Ordering, collections::HashMap};

pub(super) struct Folder {
    pub path: String,
    pub members: Vec<usize>,
}

impl ArchivePage {
    pub(super) fn browse(&mut self, folder: Option<String>) {
        self.folder = folder;
        self.query.clear();
        self.filter();
    }

    pub(super) fn picked(&self, index: usize) -> bool {
        if let Some(group) = self.folders.get(&index) {
            return group.members.len() <= self.selected.len()
                && group.members.iter().all(|i| self.selected.contains(i));
        }
        self.selected.contains(&index)
    }

    pub(super) fn breadcrumbs(&mut self, ui: &mut Ui, l: f32, y: f32, right: f32) {
        let Some(current) = self.folder.as_deref() else {
            return;
        };
        if !self.query.is_empty() {
            label(
                ui.painter(),
                l + 2.,
                y,
                "正在搜索全部路径 · 清除搜索后回到原目录",
                font(13.),
                colors(ui).muted,
            );
            return;
        }
        let mut go = None;
        let root = current.is_empty();
        if button(
            ui,
            xy(l, y - 14., 72., 28.),
            "根目录",
            Some(Icon::Folder),
            Style::Flat,
        ) {
            go = Some(String::new());
        }
        if !root {
            let parts = current.split('/').collect::<Vec<_>>();
            let mut x = l + 82.;
            let mut path = String::new();
            let start = parts.len().saturating_sub(3);
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    path.push('/');
                }
                path.push_str(part);
                if i < start {
                    continue;
                }
                let width = ((right - l - 182.) / 3.).clamp(54., 168.);
                label(
                    ui.painter(),
                    x,
                    y,
                    if i == start && start > 0 { "…" } else { "/" },
                    font(13.),
                    colors(ui).muted,
                );
                let rect = xy(x + 15., y - 14., width - 16., 28.);
                let response = ui
                    .interact(rect, ui.id().with(("crumb", i)), Sense::click())
                    .on_hover_text(&path);
                if response.clicked() {
                    go = Some(path.clone());
                }
                let pal = colors(ui);
                clipped(
                    ui,
                    rect,
                    part,
                    font(13.),
                    if response.hovered() {
                        pal.accent
                    } else {
                        pal.ink
                    },
                );
                x += width;
            }
            if button(
                ui,
                xy(right - 87., y - 14., 87., 28.),
                "上一级",
                Some(Icon::Up),
                Style::Flat,
            ) {
                go = Some(
                    current
                        .rsplit_once('/')
                        .map(|(p, _)| p)
                        .unwrap_or_default()
                        .to_owned(),
                );
            }
        }
        if let Some(target) = go {
            self.browse(Some(target));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Column {
    Path,
    Size,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Sort {
    column: Column,
    descending: bool,
}

pub(super) fn search_id() -> Id {
    Id::new("file-search")
}

impl ArchivePage {
    /// Keep archive indices stable across sort, filter and selection.
    fn cycle_sort(&mut self, column: Column) {
        let first_descending = column == Column::Size;
        self.sort = match self.sort {
            Some(s) if s.column == column && s.descending == first_descending => Some(Sort {
                column,
                descending: !first_descending,
            }),
            Some(s) if s.column == column => None,
            _ => Some(Sort {
                column,
                descending: first_descending,
            }),
        };
        self.order.clear();
        let Some(report) = &self.report else { return };
        if let Some(sort) = self.sort {
            self.order.extend(0..report.entries.len());
            self.order.sort_unstable_by(|&i, &j| {
                let a = &report.entries[i];
                let b = &report.entries[j];
                let cmp = match column {
                    Column::Path => a.name.cmp(&b.name),
                    Column::Size => {
                        let x = a.size.filter(|_| !a.directory);
                        let y = b.size.filter(|_| !b.directory);
                        match (x, y) {
                            (Some(x), Some(y)) => x.cmp(&y),
                            (None, Some(_)) => return Ordering::Greater,
                            (Some(_), None) => return Ordering::Less,
                            (None, None) => Ordering::Equal,
                        }
                    }
                };
                (if sort.descending { cmp.reverse() } else { cmp }).then(i.cmp(&j))
            });
        }
        self.filter();
    }

    pub(super) fn filter(&mut self) {
        self.last_pick = None;
        self.visible.clear();
        self.folders.clear();
        let Some(report) = &self.report else { return };
        if let Some(current) = &self.folder
            && self.query.is_empty()
        {
            let prefix = if current.is_empty() {
                String::new()
            } else {
                format!("{current}/")
            };
            let mut names = HashMap::new();
            let mut files = Vec::new();
            for row in 0..report.entries.len() {
                let index = self.order.get(row).copied().unwrap_or(row);
                let entry = &report.entries[index];
                let Some(relative) = entry.name.strip_prefix(&prefix) else {
                    continue;
                };
                let first = relative.split_once('/').map(|(s, _)| s);
                if entry.directory || first.is_some() {
                    let name = first.unwrap_or(relative);
                    let key = *names.entry(name).or_insert_with(|| {
                        self.visible.push(index);
                        index
                    });
                    self.folders
                        .entry(key)
                        .or_insert_with(|| Folder {
                            path: format!("{prefix}{name}"),
                            members: Vec::new(),
                        })
                        .members
                        .push(index);
                } else {
                    files.push(index);
                }
            }
            self.visible.extend(files);
            return;
        }
        let term = self.query.to_lowercase();
        let matches =
            |&i: &usize| term.is_empty() || report.entries[i].name.to_lowercase().contains(&term);
        if self.sort.is_some() {
            self.visible
                .extend(self.order.iter().copied().filter(matches));
        } else {
            self.visible
                .extend((0..report.entries.len()).filter(matches));
        }
    }

    pub(super) fn sort_heading(&mut self, ui: &mut Ui, rect: Rect, column: Column, caption: &str) {
        let response = ui
            .interact(rect, ui.id().with(("sort", column)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("点击排序，再次点击反向，第三次恢复原顺序");
        if response.clicked() {
            self.cycle_sort(column);
        }
        let selected = self.sort.filter(|s| s.column == column);
        let pal = colors(ui);
        let color = if selected.is_some() || response.hovered() || response.has_focus() {
            pal.accent
        } else {
            pal.muted
        };
        let p = ui.painter();
        let y = rect.center().y;
        let text = p.text(
            pos2(rect.left() + 3., y),
            Align2::LEFT_CENTER,
            caption,
            font(13.),
            color,
        );
        let x = text.right() + 10.;
        let arrow = |dir: f32, dy: f32| {
            p.add(eframe::egui::Shape::line(
                vec![
                    pos2(x - 3., y + dy - dir * 1.5),
                    pos2(x, y + dy + dir * 1.5),
                    pos2(x + 3., y + dy - dir * 1.5),
                ],
                Stroke::new(1.2, color),
            ));
        };
        match selected {
            Some(s) => arrow(if s.descending { 1. } else { -1. }, 0.),
            None => {
                arrow(-1., -2.5);
                arrow(1., 2.5);
            }
        }
    }

    pub(super) fn search(&mut self, ui: &mut Ui, rect: Rect) {
        let pal = colors(ui);
        let p = ui.painter().clone();
        let y = rect.center().y;
        icon(&p, pos2(rect.left() + 16., y), Icon::Search, pal.muted);
        let can_clear = !self.query.is_empty();
        let input = rect
            .shrink2(vec2(4., 3.))
            .with_min_x(rect.left() + 29.)
            .with_max_x(rect.right() - if can_clear { 30. } else { 6. });
        let response = ui.place(
            input,
            TextEdit::singleline(&mut self.query)
                .id(search_id())
                .font(font(13.))
                .frame(false)
                .desired_width(input.width())
                .hint_text(RichText::new("搜索路径   Ctrl+F").color(pal.muted)),
        );
        p.rect_stroke(
            rect,
            6,
            Stroke::new(
                1.,
                if response.has_focus() {
                    pal.accent
                } else {
                    pal.border
                },
            ),
            StrokeKind::Inside,
        );
        let mut clear = false;
        if can_clear {
            let c = pos2(rect.right() - 16., y);
            let x = ui
                .interact(
                    Rect::from_center_size(c, vec2(24., 28.)),
                    ui.id().with("clear-filter"),
                    Sense::click(),
                )
                .on_hover_text("清除搜索")
                .on_hover_cursor(CursorIcon::PointingHand);
            let stroke = Stroke::new(
                1.35,
                if x.hovered() || x.has_focus() {
                    pal.ink
                } else {
                    pal.muted
                },
            );
            for d in [vec2(4., 4.), vec2(-4., 4.)] {
                p.line_segment([c - d, c + d], stroke);
            }
            clear = x.clicked();
        }
        if clear {
            self.query.clear();
            response.request_focus();
        }
        if response.changed() || clear {
            self.filter();
        }
    }
}
