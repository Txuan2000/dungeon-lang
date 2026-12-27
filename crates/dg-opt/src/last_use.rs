use crate::{each_block, place_type, root, walk, walk_op, walk_place, walk_rv, Node};
use dg_ir::*;
use std::collections::BTreeSet;

type Set = BTreeSet<LocalId>;

pub fn move_last_uses(p: &mut Program) -> usize {
    let types = Types::new(&p.types);
    p.funcs
        .iter_mut()
        .filter(|f| f.extern_c.is_none())
        .map(|f| in_function(f, &types))
        .sum()
}

struct Types<'a> {
    all: &'a [TypeDef],
    plain: Vec<bool>,
    stores: Vec<bool>,
}

impl<'a> Types<'a> {
    fn new(all: &'a [TypeDef]) -> Types<'a> {
        let mut t = Types {
            all,
            plain: vec![true; all.len()],
            stores: vec![false; all.len()],
        };
        loop {
            let plain: Vec<bool> = t.each_type(|t, x| t.plain(x), true);
            let changed = plain != t.plain;
            t.plain = plain;
            if !changed {
                break;
            }
        }
        loop {
            let stores: Vec<bool> = t.each_type(|t, x| t.can_store_a_borrow(x), false);
            let changed = stores != t.stores;
            t.stores = stores;
            if !changed {
                return t;
            }
        }
    }

    fn each_type(&self, test: impl Fn(&Self, &Ty) -> bool, all_must: bool) -> Vec<bool> {
        self.all
            .iter()
            .map(|d| {
                let parts: Vec<&Ty> = match &d.kind {
                    TypeDefKind::Struct { fields, .. } => fields.iter().map(|x| &x.1).collect(),
                    TypeDefKind::Enum { variants } => variants.iter().flat_map(|v| &v.1).collect(),
                };
                match all_must {
                    true => d.c_name.is_none() && parts.into_iter().all(|x| test(self, x)),
                    false => d.c_name.is_some() || parts.into_iter().any(|x| test(self, x)),
                }
            })
            .collect()
    }

    fn plain(&self, t: &Ty) -> bool {
        match t {
            Ty::Unit | Ty::Never | Ty::Bool | Ty::Char | Ty::Int(_) | Ty::Float(_) | Ty::Str => {
                true
            }
            Ty::List(t) | Ty::Array(t, _) => self.plain(t),
            Ty::Dict(k, v) => self.plain(k) && self.plain(v),
            Ty::Adt(i) => self.plain[*i],
            _ => false,
        }
    }

    fn can_store_a_borrow(&self, t: &Ty) -> bool {
        match t {
            Ty::Ref(t) => !self.plain(t),
            Ty::List(t) | Ty::Array(t, _) => self.can_store_a_borrow(t),
            Ty::Dict(k, v) => self.can_store_a_borrow(k) || self.can_store_a_borrow(v),
            Ty::Adt(i) => self.stores[*i],
            t => !self.plain(t),
        }
    }
}

struct Uses<'a> {
    types: &'a Types<'a>,
    locals: Vec<Ty>,
    candidates: Set,
    borrowed_by: Vec<Set>,
}

#[derive(Default)]
struct Exits {
    on_break: Set,
    on_continue: Set,
}

fn in_function(f: &mut Func, types: &Types) -> usize {
    let mut copied = Set::new();
    let mut dropped = Set::new();
    let mut aliased = Set::new();
    let locals: Vec<Ty> = f.locals.iter().map(|l| l.ty.clone()).collect();
    each_block(&mut f.body, &mut |b| {
        for (i, s) in b.iter().enumerate() {
            match s {
                Stmt::Assign(Place::Local(_), Rvalue::Clone(Place::Local(y))) => {
                    copied.insert(*y);
                }
                Stmt::Drop(Place::Local(y)) => {
                    dropped.insert(*y);
                }
                Stmt::Assign(_, Rvalue::Use(Operand::Copy(p))) => {
                    let shared = place_type(types.all, &locals, p).is_none_or(|t| !t.is_copy());
                    if shared && !emptied(p, b.get(i + 1)) {
                        aliased.insert(root(p));
                    }
                }
                _ => {}
            }
        }
    });
    let mut uses = Uses {
        types,
        candidates: copied
            .intersection(&dropped)
            .copied()
            .filter(|y| types.plain(&locals[*y]) && !f.captures.contains(y) && !aliased.contains(y))
            .collect(),
        borrowed_by: vec![Set::new(); locals.len()],
        locals,
    };
    uses.follow_borrows(&mut f.body);
    let mut moved = 0;
    if !uses.candidates.is_empty() {
        uses.block(
            &mut f.body,
            Set::new(),
            &Exits::default(),
            &mut Some(&mut moved),
        );
    }
    moved
}

fn emptied(p: &Place, next: Option<&Stmt>) -> bool {
    matches!(
        (p, next),
        (Place::Local(y), Some(Stmt::Assign(Place::Local(z), Rvalue::Zero(_)))) if y == z
    )
}

impl Uses<'_> {
    fn add_owners(&self, x: LocalId, out: &mut Set) {
        if self.candidates.contains(&x) {
            out.insert(x);
        }
        out.extend(self.borrowed_by[x].intersection(&self.candidates));
    }

    fn follow_borrows(&mut self, body: &mut Vec<Stmt>) {
        let mut changed = !self.candidates.is_empty();
        while changed {
            changed = false;
            each_block(body, &mut |b| {
                for s in b {
                    changed |= match s {
                        Stmt::Assign(dest, rv) => self.follow(Some(dest), rv),
                        Stmt::Eval(rv) => self.follow(None, rv),
                        _ => false,
                    };
                }
            });
        }
    }

    fn follow(&mut self, dest: Option<&Place>, rv: &mut Rvalue) -> bool {
        let owners = self.owners_reached_by(rv);
        if owners.is_empty() {
            return false;
        }
        let kept_by = dest.and_then(|d| {
            let ty = place_type(self.types.all, &self.locals, d);
            ty.is_none_or(|t| !self.types.plain(t)).then_some((d, ty))
        });
        let traceable = match kept_by {
            None => true,
            Some((Place::Local(_), Some(ty))) => !matches!(ty, Ty::Ptr(_)),
            Some(_) => false,
        };
        if !traceable || self.may_store_a_borrow(rv) {
            self.candidates.retain(|y| !owners.contains(y));
            return true;
        }
        let Some((dest, _)) = kept_by else {
            return false;
        };
        let known = &mut self.borrowed_by[root(dest)];
        let before = known.len();
        known.extend(owners);
        known.len() > before
    }

    fn owners_reached_by(&self, rv: &mut Rvalue) -> Set {
        let mut out = Set::new();
        if let Rvalue::Ref(p) = rv {
            self.add_owners(root(p), &mut out);
        }
        walk_rv(rv, &mut |n| {
            if let Node::Place(p) = n {
                let x = root(p);
                if !self.types.plain(&self.locals[x]) {
                    self.add_owners(x, &mut out);
                }
            }
        });
        out
    }

    fn may_store_a_borrow(&self, rv: &Rvalue) -> bool {
        let args: Vec<&Operand> = match rv {
            Rvalue::Call(_, args) | Rvalue::Builtin(_, args, _) => args.iter().collect(),
            Rvalue::CallFn(..) | Rvalue::CallCFn(..) => return true,
            _ => return false,
        };
        args.into_iter().any(|a| match a {
            Operand::Const(_) => false,
            Operand::Copy(p) => place_type(self.types.all, &self.locals, p)
                .is_none_or(|t| self.types.can_store_a_borrow(t)),
        })
    }

    fn block(
        &self,
        body: &mut Vec<Stmt>,
        mut live: Set,
        exits: &Exits,
        moved: &mut Option<&mut usize>,
    ) -> Set {
        for i in (0..body.len()).rev() {
            if let (Some(moved), Stmt::Assign(Place::Local(to), Rvalue::Clone(Place::Local(y)))) =
                (moved.as_mut(), &body[i])
            {
                let (to, y) = (*to, *y);
                if to != y && self.candidates.contains(&y) && !live.contains(&y) {
                    let value = Rvalue::Use(Operand::Copy(Place::Local(y)));
                    let empty = Rvalue::Zero(self.locals[y].clone());
                    body[i] = Stmt::Assign(Place::Local(to), value);
                    body.insert(i + 1, Stmt::Assign(Place::Local(y), empty));
                    **moved += 1;
                }
            }
            live = self.statement(&mut body[i], live, exits, moved);
        }
        live
    }

    fn statement(
        &self,
        s: &mut Stmt,
        mut live: Set,
        exits: &Exits,
        moved: &mut Option<&mut usize>,
    ) -> Set {
        match s {
            Stmt::Drop(Place::Local(y)) if self.candidates.contains(y) => {}
            Stmt::Assign(Place::Local(y), rv) => {
                live.remove(y);
                walk_rv(rv, &mut |n| self.mention(n, &mut live));
            }
            Stmt::Assign(..) | Stmt::Eval(_) | Stmt::Drop(_) => {
                walk(std::slice::from_mut(s), &mut |n| self.mention(n, &mut live));
            }
            Stmt::Return(_) => {
                live = Set::new();
                walk(std::slice::from_mut(s), &mut |n| self.mention(n, &mut live));
            }
            Stmt::Break => live = exits.on_break.clone(),
            Stmt::Continue => live = exits.on_continue.clone(),
            Stmt::If { cond, then, els } => {
                let other = self.block(els, live.clone(), exits, moved);
                live = self.block(then, live, exits, moved);
                live.extend(other);
                walk_op(cond, &mut |n| self.mention(n, &mut live));
            }
            Stmt::Switch {
                scrut,
                cases,
                default,
            } => {
                let after = live;
                live = self.block(default, after.clone(), exits, moved);
                for (_, b) in cases {
                    live.extend(self.block(b, after.clone(), exits, moved));
                }
                walk_place(scrut, &mut |n| self.mention(n, &mut live));
            }
            Stmt::Contract(_, b) => {
                let inside = self.block(b, live.clone(), exits, moved);
                live.extend(inside);
            }
            Stmt::Loop(b) => {
                let mut exits = Exits {
                    on_break: live,
                    on_continue: Set::new(),
                };
                loop {
                    let head = self.block(b, exits.on_continue.clone(), &exits, &mut None);
                    if head.is_subset(&exits.on_continue) {
                        break;
                    }
                    exits.on_continue.extend(head);
                }
                live = exits.on_continue.clone();
                if moved.is_some() {
                    self.block(b, exits.on_continue.clone(), &exits, moved);
                }
            }
        }
        live
    }

    fn mention(&self, n: Node, live: &mut Set) {
        if let Node::Place(p) = n {
            self.add_owners(root(p), live);
        }
    }
}
