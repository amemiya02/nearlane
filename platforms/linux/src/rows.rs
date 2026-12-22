//! Keeps the widgets of a list in step with its items. What stays keeps its widget, so nothing
//! flickers, jumps or loses the focus while transfers go on.

use std::collections::HashSet;

use gtk::prelude::*;

/// Something that holds widgets in order.
pub trait Container {
    type Child;
    /// Put it behind another one, or first.
    fn insert(&self, child: &Self::Child, after: Option<&Self::Child>);
    fn remove(&self, child: &Self::Child);
}

impl Container for gtk::Box {
    type Child = gtk::Box;

    fn insert(&self, child: &gtk::Box, after: Option<&gtk::Box>) {
        self.insert_child_after(child, after);
    }

    fn remove(&self, child: &gtk::Box) {
        BoxExt::remove(self, child);
    }
}

impl Container for gtk::ListBox {
    type Child = gtk::ListBoxRow;

    fn insert(&self, child: &gtk::ListBoxRow, after: Option<&gtk::ListBoxRow>) {
        gtk::ListBox::insert(self, child, after.map_or(0, |row| row.index() + 1));
    }

    fn remove(&self, child: &gtk::ListBoxRow) {
        gtk::ListBox::remove(self, child);
    }
}

pub struct Rows<C: Container, R> {
    container: C,
    rows: Vec<(String, R)>,
}

impl<C: Container, R: AsRef<C::Child>> Rows<C, R> {
    pub fn new(container: C) -> Self {
        Self { container, rows: Vec::new() }
    }

    pub fn id(&self, index: usize) -> Option<&str> {
        self.rows.get(index).map(|(id, _)| id.as_str())
    }

    pub fn row(&self, id: &str) -> Option<&R> {
        self.rows.iter().find(|(other, _)| other == id).map(|(_, row)| row)
    }

    /// Show these items, each with an id. `update` is called for all of them, `create` for new ones.
    pub fn update<T>(&mut self, items: &[(&str, T)], create: impl Fn(&T) -> R, update: impl Fn(&R, &T)) {
        let wanted: HashSet<&str> = items.iter().map(|(id, _)| *id).collect();
        self.rows.retain(|(id, row)| {
            let stays = wanted.contains(id.as_str());
            if !stays {
                self.container.remove(row.as_ref());
            }
            stays
        });
        for (i, (id, item)) in items.iter().enumerate() {
            if self.id(i) != Some(id) {
                let row = match self.rows.iter().skip(i).position(|(other, _)| other == id) {
                    Some(distance) => {
                        let row = self.rows.remove(i + distance).1;
                        self.container.remove(row.as_ref());
                        row
                    }
                    None => create(item),
                };
                let before = i.checked_sub(1).map(|before| self.rows[before].1.as_ref());
                self.container.insert(row.as_ref(), before);
                self.rows.insert(i, ((*id).to_owned(), row));
            }
            update(&self.rows[i].1, item);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::*;

    #[derive(Clone, Default)]
    struct List(Rc<RefCell<Vec<u32>>>);

    impl Container for List {
        type Child = u32;

        fn insert(&self, child: &u32, after: Option<&u32>) {
            let mut list = self.0.borrow_mut();
            let place = after.map_or(0, |after| list.iter().position(|other| other == after).unwrap() + 1);
            list.insert(place, *child);
        }

        fn remove(&self, child: &u32) {
            self.0.borrow_mut().retain(|other| other != child);
        }
    }

    struct Row(u32);

    impl AsRef<u32> for Row {
        fn as_ref(&self) -> &u32 {
            &self.0
        }
    }

    #[test]
    fn items_keep_their_widgets_when_others_come_go_or_move() {
        let (list, created) = (List::default(), Cell::new(0));
        let mut rows = Rows::new(list.clone());
        let mut show = |ids: &[&'static str]| {
            let items: Vec<_> = ids.iter().map(|id| (*id, ())).collect();
            let create = |(): &()| {
                created.set(created.get() + 1);
                Row(created.get())
            };
            rows.update(&items, create, |_, ()| {});
            list.0.borrow().clone()
        };
        assert_eq!(show(&["a", "b", "c"]), [1, 2, 3]);
        assert_eq!(show(&["new", "a", "b", "c"]), [4, 1, 2, 3]);
        assert_eq!(show(&["c", "new", "b"]), [3, 4, 2]);
        assert_eq!(show(&["b", "a"]), [2, 5]);
        assert_eq!(show(&[]), [0; 0]);
        assert_eq!(created.get(), 5);
    }
}
