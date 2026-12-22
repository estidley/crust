//! Shadow trees.
//!
//! [`Node::parent`] and [`Node::children`] always hold the tree as it is
//! displayed: an element with a shadow root has the contents of that root as its
//! children, and a slot has the nodes that were put in it. Layout, painting and
//! hit testing need to know nothing else. Scripts and selectors see another
//! tree, which [`Node::dom_parent`] and [`Node::dom_children`] give. Nodes only
//! carry [`ShadowLinks`] where the two differ.

use std::collections::HashMap;

use blitz_traits::node_id::NodeId;
use markup5ever::{QualName, local_name, ns};
use style::author_styles::AuthorStyles;
use style::invalidation::element::restyle_hints::RestyleHint;
use style::stylesheets::DocumentStyleSheet;
use style::stylist::CascadeData;
use thin_vec::ThinVec;

use crate::layout::damage::ALL_DAMAGE;
use crate::node::{ElementData, NodeData, NodeFlags};
use crate::{BaseDocument, Node};

/// How a node is linked to the tree that scripts see, where that is not the
/// displayed one.
#[derive(Default)]
pub struct ShadowLinks {
    /// The parent that scripts see. `None` if it is the displayed one.
    dom_parent: Option<NodeId>,
    /// The children that scripts see. `None` if they are the displayed ones.
    dom_children: Option<ThinVec<NodeId>>,
    /// The element's shadow root.
    root: Option<NodeId>,
    /// The nodes that are in this slot.
    assigned: ThinVec<NodeId>,
    /// The nodes that a script chose for this slot.
    chosen: ThinVec<NodeId>,
    /// What a shadow root has in addition to other nodes.
    tree: Option<Box<ShadowTree>>,
}

/// What a shadow root has in addition to other nodes.
struct ShadowTree {
    host: NodeId,
    /// Whether scripts fill the slots, instead of the `slot` attributes.
    manual: bool,
    /// The slots in the tree, in tree order.
    slots: ThinVec<NodeId>,
    /// The owners of the style sheets that scripts added to the tree.
    adopted: Vec<NodeId>,
    styles: AuthorStyles<DocumentStyleSheet>,
}

impl Node {
    /// The parent that scripts and selectors see.
    pub fn dom_parent(&self) -> Option<NodeId> {
        let own = self.shadow.as_ref().and_then(|links| links.dom_parent);
        own.or(self.parent)
    }

    /// The children that scripts and selectors see.
    pub fn dom_children(&self) -> &[NodeId] {
        let own = self
            .shadow
            .as_ref()
            .and_then(|links| links.dom_children.as_ref());
        own.unwrap_or(&self.children)
    }

    pub(crate) fn dom_children_mut(&mut self) -> &mut ThinVec<NodeId> {
        let own = self
            .shadow
            .as_mut()
            .and_then(|links| links.dom_children.as_mut());
        own.unwrap_or(&mut self.children)
    }

    /// The element's shadow root.
    pub fn shadow_root(&self) -> Option<NodeId> {
        self.shadow.as_ref()?.root
    }

    /// The element that this shadow root belongs to.
    pub fn shadow_host(&self) -> Option<NodeId> {
        Some(self.shadow.as_ref()?.tree.as_ref()?.host)
    }

    pub fn is_shadow_root(&self) -> bool {
        self.shadow_host().is_some()
    }

    /// Whether this is a slot that nodes can be put in.
    pub fn is_slot(&self) -> bool {
        self.containing_shadow.is_some() && self.data.is_element_with_tag_name(&local_name!("slot"))
    }

    /// The slot that the node is in.
    pub fn assigned_slot(&self) -> Option<NodeId> {
        let own = self.shadow.as_ref()?.dom_parent?;
        self.parent
            .filter(|&parent| parent != own && self.with(parent).is_slot())
    }

    /// The nodes that are in this slot, without those that it shows when empty.
    pub fn assigned_nodes(&self) -> &[NodeId] {
        self.shadow.as_ref().map_or(&[], |links| &links.assigned)
    }

    pub(crate) fn shadow_style_data(&self) -> Option<&CascadeData> {
        Some(&self.shadow.as_ref()?.tree.as_ref()?.styles.data)
    }

    fn links(&mut self) -> &mut ShadowLinks {
        self.shadow.get_or_insert_default()
    }

    fn tree_mut(&mut self) -> Option<&mut ShadowTree> {
        self.shadow.as_mut()?.tree.as_deref_mut()
    }

    /// Whether the children that scripts see are displayed somewhere else.
    fn shows_others(&self) -> bool {
        self.shadow
            .as_ref()
            .is_some_and(|links| links.dom_children.is_some() || links.tree.is_some())
    }

    /// Have the node and everything above it styled and laid out again.
    fn mark_changed(&mut self) {
        self.insert_damage(ALL_DAMAGE);
        // Nodes keep their marks while they are not displayed, so a marked one doesn't
        // mean that those above it are marked as well.
        let mut next = Some(self.id);
        while let Some(node) = next.and_then(|id| self.tree().get(id)) {
            node.set_dirty_descendants();
            if let Some(flag) = node.damaged_descendants_flag() {
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            next = node.parent;
        }
    }
}

impl BaseDocument {
    /// Give an element a shadow root, and return it.
    pub fn attach_shadow(&mut self, host_id: NodeId, manual: bool) -> NodeId {
        let name = QualName::new(None, ns!(html), "#document-fragment".into());
        let root_id = self.create_node(NodeData::Element(Box::new(ElementData::new(
            name,
            Vec::new(),
        ))));
        let connected = self.nodes[host_id].flags.is_in_document();
        let root = &mut self.nodes[root_id];
        root.containing_shadow = Some(root_id);
        root.flags.set(NodeFlags::IS_IN_DOCUMENT, connected);
        root.links().tree = Some(Box::new(ShadowTree {
            host: host_id,
            manual,
            slots: ThinVec::new(),
            adopted: Vec::new(),
            styles: AuthorStyles::new(),
        }));
        let host = &mut self.nodes[host_id];
        let children = std::mem::take(&mut host.children);
        for &child_id in &children {
            self.nodes[child_id].links().dom_parent = Some(host_id);
            self.display_in(child_id, None);
        }
        let host = &mut self.nodes[host_id];
        host.links().dom_children = Some(children);
        host.links().root = Some(root_id);
        host.mark_changed();
        self.shadow_roots.push(root_id);
        root_id
    }

    /// Whether any node in the document has a shadow root.
    pub fn has_shadow_roots(&self) -> bool {
        !self.shadow_roots.is_empty()
    }

    /// The element that `target` is seen as from `viewer`, which does not see
    /// into shadow trees that it is not in itself.
    pub fn retarget(&self, mut target: NodeId, viewer: NodeId) -> NodeId {
        let shadow = |id: NodeId| self.get_node(id)?.containing_shadow;
        let host = |root: NodeId| self.nodes[root].shadow_host();
        while let Some(root) = shadow(target) {
            let around = std::iter::successors(shadow(viewer), |&root| shadow(host(root)?));
            if around.into_iter().any(|around| around == root) {
                break;
            }
            let Some(host) = host(root) else { break };
            target = host;
        }
        target
    }

    /// The way of an event through the document: each node that it passes, and
    /// its target as that node sees it. `chain` holds the displayed ancestors of
    /// the target. Also says whether the event stays inside of a shadow tree.
    pub fn event_path(&self, chain: &[NodeId], composed: bool) -> (Vec<(NodeId, NodeId)>, bool) {
        let mut path = Vec::with_capacity(chain.len() + 4);
        let Some(&target) = chain.first() else {
            return (path, false);
        };
        let own_root = self
            .get_node(target)
            .and_then(|node| node.containing_shadow);
        for &node_id in chain {
            path.push((node_id, self.retarget(target, node_id)));
            let parent = self.get_node(node_id).and_then(Node::dom_parent);
            if let Some(root) = parent.filter(|&id| self.nodes[id].is_shadow_root()) {
                path.push((root, self.retarget(target, root)));
                if !composed && Some(root) == own_root {
                    return (path, true);
                }
            }
        }
        (path, false)
    }

    /// The ancestors that scripts see, from the nearest to the farthest.
    pub(crate) fn dom_ancestors(&self, node_id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let parent = |id: NodeId| self.get_node(id)?.dom_parent();
        std::iter::successors(parent(node_id), move |&id| parent(id))
    }

    /// Call `visit` for a node and everything below it, in shadow trees as well.
    pub(crate) fn visit_with_shadows(
        &mut self,
        node_id: NodeId,
        visit: &mut impl FnMut(NodeId, &mut BaseDocument),
    ) {
        visit(node_id, self);
        if self.nodes[node_id].shadow.is_none() {
            let children = std::mem::take(&mut self.nodes[node_id].children);
            for &child_id in &children {
                self.visit_with_shadows(child_id, visit);
            }
            self.nodes[node_id].children = children;
            return;
        }
        if let Some(root_id) = self.nodes[node_id].shadow_root() {
            self.visit_with_shadows(root_id, visit);
        }
        for child_id in self.nodes[node_id].dom_children().to_vec() {
            self.visit_with_shadows(child_id, visit);
        }
    }

    /// The node and everything below it that scripts see, in tree order.
    fn dom_subtree(&self, node_id: NodeId) -> Vec<NodeId> {
        let mut found = Vec::new();
        let mut stack = vec![node_id];
        while let Some(id) = stack.pop() {
            let Some(node) = self.get_node(id) else {
                continue;
            };
            found.push(id);
            stack.extend(node.dom_children().iter().rev());
        }
        found
    }

    /// Take a node out of its parent, and return where it was. The slots have to
    /// be filled again afterwards.
    pub(crate) fn unlink(&mut self, node_id: NodeId, parent_id: NodeId) -> usize {
        let index = self.nodes[parent_id].index_of_child(node_id).unwrap_or(0);
        self.nodes[parent_id]
            .dom_children_mut()
            .retain(|id| *id != node_id);
        let node = &mut self.nodes[node_id];
        let shown_in = node.parent.take();
        if let Some(links) = &mut node.shadow {
            links.dom_parent = None;
        }
        if let Some(shown_in) = shown_in.filter(|&id| id != parent_id) {
            if let Some(slot) = self.nodes.get_mut(shown_in) {
                slot.children.retain(|id| *id != node_id);
                slot.mark_changed();
            }
        }
        index
    }

    /// Link a node to the parent whose children it was added to.
    pub(crate) fn link(&mut self, node_id: NodeId, parent_id: NodeId) {
        let elsewhere = self.nodes[parent_id].shows_others();
        let node = &mut self.nodes[node_id];
        node.parent = (!elsewhere).then_some(parent_id);
        if elsewhere {
            node.links().dom_parent = Some(parent_id);
        } else if let Some(links) = &mut node.shadow {
            links.dom_parent = None;
        }
        let shadow = self.nodes[parent_id].containing_shadow;
        self.enter_shadow(node_id, shadow);
    }

    /// Note which shadow tree a node and everything below it is in.
    pub(crate) fn enter_shadow(&mut self, node_id: NodeId, shadow: Option<NodeId>) {
        if self.nodes[node_id].containing_shadow != shadow {
            for id in self.dom_subtree(node_id) {
                self.nodes[id].containing_shadow = shadow;
            }
        }
    }

    /// Fill the slots again that a change to the children of `parent_id` can
    /// have an effect on. `changed` are the children that came or went.
    pub(crate) fn children_changed(&mut self, parent_id: NodeId, changed: &[NodeId]) {
        let parent = &self.nodes[parent_id];
        let inside = parent.containing_shadow;
        if let Some(root_id) = parent.shadow_root() {
            self.fill_slots(root_id);
        }
        if let Some(root_id) = inside {
            let slot = local_name!("slot");
            let is_slot = |id: &NodeId| self.nodes[*id].data.is_element_with_tag_name(&slot);
            let has_slots = |id: &NodeId| self.dom_subtree(*id).iter().any(is_slot);
            if root_id == parent_id || changed.iter().any(has_slots) {
                self.fill_slots(root_id);
            }
        }
    }

    /// Fill the slots again after all children of a node in a shadow tree were dropped.
    pub(crate) fn slots_may_have_gone(&mut self, node_id: NodeId) {
        let root_id = self.nodes[node_id].containing_shadow;
        let Some(root_id) = root_id.filter(|&id| id != node_id) else {
            return;
        };
        let tree = self.nodes[root_id].tree_mut();
        if tree.is_some_and(|tree| !tree.slots.is_empty()) {
            self.fill_slots(root_id);
        }
    }

    /// Work out what each slot of a shadow tree holds, and display it there.
    pub(crate) fn fill_slots(&mut self, root_id: NodeId) {
        let mut slots = self.dom_subtree(root_id);
        slots.retain(|&id| self.nodes[id].is_slot());
        let Some(tree) = self.nodes[root_id].tree_mut() else {
            return;
        };
        let (host_id, manual) = (tree.host, tree.manual);
        let old_slots = std::mem::replace(&mut tree.slots, slots.iter().copied().collect());
        let Some(host) = self.get_node(host_id) else {
            return;
        };
        let light = host.dom_children().to_vec();

        let mut filled: Vec<ThinVec<NodeId>> = vec![ThinVec::new(); slots.len()];
        let mut places: HashMap<NodeId, usize> = HashMap::new();
        if manual {
            for (index, &slot_id) in slots.iter().enumerate() {
                let links = self.nodes[slot_id].shadow.as_ref();
                for &id in links.map_or(&[][..], |links| &links.chosen) {
                    let is_light = self.get_node(id).and_then(Node::dom_parent) == Some(host_id);
                    if is_light && !places.contains_key(&id) {
                        places.insert(id, index);
                        filled[index].push(id);
                    }
                }
            }
        } else {
            let mut names: HashMap<&str, usize> = HashMap::new();
            for (index, &slot_id) in slots.iter().enumerate() {
                let name = self.nodes[slot_id].attr(local_name!("name")).unwrap_or("");
                names.entry(name).or_insert(index);
            }
            for &id in &light {
                let node = &self.nodes[id];
                let name = match &node.data {
                    NodeData::Element(_) => node.attr(local_name!("slot")).unwrap_or(""),
                    NodeData::Text(_) => "",
                    _ => continue,
                };
                if let Some(&index) = names.get(name) {
                    places.insert(id, index);
                    filled[index].push(id);
                }
            }
        }

        // What is in no slot is not displayed.
        for &id in light.iter().filter(|id| !places.contains_key(id)) {
            self.display_in(id, None);
        }
        for slot_id in old_slots {
            if !slots.contains(&slot_id) && self.nodes.contains_key(slot_id) {
                self.fill_slot(slot_id, ThinVec::new());
            }
        }
        for (&slot_id, nodes) in slots.iter().zip(filled) {
            self.fill_slot(slot_id, nodes);
        }
        let shown = self.nodes[root_id].children.clone();
        for &id in &shown {
            self.display_in(id, Some(host_id));
        }
        let host = &mut self.nodes[host_id];
        if host.children != shown {
            host.children = shown;
            host.mark_changed();
        }
    }

    fn fill_slot(&mut self, slot_id: NodeId, nodes: ThinVec<NodeId>) {
        let slot = &mut self.nodes[slot_id];
        let unchanged = slot.assigned_nodes() == &nodes[..];
        if unchanged && nodes.is_empty() {
            return;
        }
        if nodes.is_empty() {
            // The slot shows its own children when it is empty.
            if let Some(own) = slot.links().dom_children.take() {
                for &id in &own {
                    self.display_in(id, Some(slot_id));
                }
                self.nodes[slot_id].children = own;
            }
        } else {
            if slot.links().dom_children.is_none() {
                let own = std::mem::take(&mut slot.children);
                for &id in &own {
                    self.nodes[id].links().dom_parent = Some(slot_id);
                    self.display_in(id, None);
                }
                self.nodes[slot_id].links().dom_children = Some(own);
            }
            for &id in &nodes {
                self.display_in(id, Some(slot_id));
            }
            self.nodes[slot_id].children = nodes.clone();
        }
        if !unchanged {
            let slot = &mut self.nodes[slot_id];
            slot.links().assigned = nodes;
            slot.mark_changed();
            self.changed_slots.push(slot_id);
        }
    }

    /// Display a node in another place, or in none.
    fn display_in(&mut self, node_id: NodeId, parent_id: Option<NodeId>) {
        if self.nodes[node_id].parent == parent_id {
            return;
        }
        if parent_id.is_none() {
            // Scripts that ask for its box or its styles get empty ones.
            self.iter_subtree_mut(node_id, |id, doc| {
                let node = &mut doc.nodes[id];
                node.layout_parent.set(None);
                node.invalidate_layout_cache();
                if node.is_element() {
                    *node.final_layout_mut() = taffy::Layout::new();
                    *node.unrounded_layout_mut() = taffy::Layout::new();
                }
            });
        }
        let node = &mut self.nodes[node_id];
        node.parent = parent_id;
        if let Some(parent_id) = parent_id {
            if node.is_element() && node.primary_styles().is_some() {
                node.set_restyle_hint(RestyleHint::restyle_subtree());
            }
            node.insert_damage(ALL_DAMAGE);
            self.nodes[parent_id].mark_changed();
        }
    }

    /// Put the nodes that a script chose in a slot.
    pub fn assign_to_slot(&mut self, slot_id: NodeId, nodes: &[NodeId]) {
        let Some(root_id) = self.nodes[slot_id].containing_shadow else {
            return;
        };
        for &other in &self.dom_subtree(root_id) {
            if let Some(links) = &mut self.nodes[other].shadow {
                links.chosen.retain(|id| !nodes.contains(id));
            }
        }
        self.nodes[slot_id].links().chosen = nodes.iter().copied().collect();
        self.fill_slots(root_id);
    }

    /// The slots whose contents changed since the last time this was asked.
    pub fn take_changed_slots(&mut self) -> Vec<NodeId> {
        let mut slots = std::mem::take(&mut self.changed_slots);
        let mut seen = std::collections::HashSet::new();
        slots.retain(|id| self.nodes.contains_key(*id) && seen.insert(*id));
        slots
    }

    /// Fill the slots again after a change to an attribute that says which node
    /// goes where.
    pub(crate) fn slot_attribute_changed(&mut self, node_id: NodeId) {
        let node = &self.nodes[node_id];
        let inside = node.containing_shadow.filter(|_| node.is_slot());
        let parent = node
            .dom_parent()
            .and_then(|id| self.nodes[id].shadow_root());
        for root_id in inside.into_iter().chain(parent) {
            self.fill_slots(root_id);
        }
    }

    // --- Style sheets of shadow trees ---

    /// Whether the style sheet of a node counts for the whole document.
    pub(crate) fn is_document_sheet(&self, owner_id: NodeId) -> bool {
        !self.made_sheets.contains(&owner_id)
            && self
                .get_node(owner_id)
                .is_none_or(|node| node.containing_shadow.is_none())
    }

    /// Make a `<style>` element that is not in the document the owner of a style
    /// sheet that scripts can add to documents and shadow trees.
    pub fn make_adoptable(&mut self, owner_id: NodeId) {
        self.made_sheets.insert(owner_id);
        self.process_style_element(owner_id);
    }

    /// Set the style sheets that scripts added to a shadow tree, or to the document.
    pub fn adopt_sheets(&mut self, root_id: Option<NodeId>, owners: Vec<NodeId>) {
        if let Some(root_id) = root_id {
            if let Some(tree) = self.nodes[root_id].tree_mut() {
                tree.adopted = owners;
                self.stale_shadow_styles.insert(root_id);
            }
            return;
        }
        let guard = self.guard.read();
        let sheets = |owners: &[NodeId]| -> Vec<DocumentStyleSheet> {
            owners
                .iter()
                .filter_map(|id| self.nodes_to_stylesheet.get(id).cloned())
                .collect()
        };
        let (old, new) = (sheets(&self.adopted_sheets), sheets(&owners));
        for sheet in old {
            self.stylist.remove_stylesheet(sheet, &guard);
        }
        for sheet in new {
            self.stylist.append_stylesheet(sheet, &guard);
        }
        drop(guard);
        self.adopted_sheets = owners;
        self.nodes.touch();
    }

    /// Note a change to a style sheet that does not count for the whole document.
    pub(crate) fn shadow_sheet_changed(&mut self, owner_id: NodeId) {
        self.nodes.touch();
        let inside = self
            .get_node(owner_id)
            .and_then(|node| node.containing_shadow);
        self.stale_shadow_styles.extend(inside);
        for &root_id in &self.shadow_roots {
            let links = self.get_node(root_id).and_then(|node| node.shadow.as_ref());
            let tree = links.and_then(|links| links.tree.as_ref());
            if tree.is_some_and(|tree| tree.adopted.contains(&owner_id)) {
                self.stale_shadow_styles.insert(root_id);
            }
        }
    }

    /// Have the styles of all shadow trees worked out again.
    pub(crate) fn mark_shadow_styles_stale(&mut self) {
        self.nodes.touch();
        self.shadow_roots.retain(|id| self.nodes.contains_key(*id));
        self.stale_shadow_styles.extend(&self.shadow_roots);
    }

    /// Work out the styles of the shadow trees whose style sheets changed.
    pub(crate) fn flush_shadow_styles(&mut self) {
        if self.stale_shadow_styles.is_empty() {
            return;
        }
        // Stylo keeps the styles of equal trees, and tells sheets apart by where they
        // are in memory. A sheet that a script changed is still in the same place.
        let stale = std::mem::take(&mut self.stale_shadow_styles);
        for &root_id in &stale {
            if let Some(tree) = self.get_node_mut(root_id).and_then(Node::tree_mut) {
                tree.styles = AuthorStyles::new();
            }
        }
        self.stylist.remove_unique_author_data_cache_entries();
        for root_id in stale {
            let Some(root) = self.get_node(root_id) else {
                continue;
            };
            if !root.flags.is_in_document() {
                self.stale_shadow_styles.insert(root_id);
                continue;
            }
            let mut owners = self.dom_subtree(root_id);
            let Some(tree) = self.nodes[root_id].tree_mut() else {
                continue;
            };
            owners.extend(&tree.adopted);
            let host_id = tree.host;
            let guard = self.guard.read();
            let mut styles = AuthorStyles::new();
            for owner_id in owners {
                if let Some(sheet) = self.nodes_to_stylesheet.get(&owner_id) {
                    styles.stylesheets.append_stylesheet(sheet.clone(), &guard);
                }
            }
            styles.flush(&mut self.stylist, &guard);
            drop(guard);
            if let Some(tree) = self.nodes[root_id].tree_mut() {
                tree.styles = styles;
            }
            self.nodes[host_id].set_restyle_hint(RestyleHint::restyle_subtree());
        }
    }

    /// Stylo finds out by itself which elements of a tree a change has an effect
    /// on, but not for those that slots and parts bring in from other trees.
    pub(crate) fn restyle_across_shadows(&mut self, node_id: NodeId) {
        let node = &self.nodes[node_id];
        for root_id in node.containing_shadow.into_iter().chain(node.shadow_root()) {
            let root = &self.nodes[root_id];
            let reaches_out = root
                .shadow_style_data()
                .is_some_and(|data| data.any_slotted_rule() || data.any_part_rule());
            if let Some(host_id) = root.shadow_host().filter(|_| reaches_out) {
                self.nodes[host_id].set_restyle_hint(RestyleHint::restyle_subtree());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use markup5ever::{QualName, ns};

    use crate::{BaseDocument, DocumentConfig, ElementData, NodeData, NodeId};

    fn element(doc: &mut BaseDocument, name: &str) -> NodeId {
        let name = QualName::new(None, ns!(html), name.into());
        doc.create_node(NodeData::Element(Box::new(ElementData::new(
            name,
            Vec::new(),
        ))))
    }

    fn attribute(doc: &mut BaseDocument, node: NodeId, name: &str, value: &str) {
        let name = QualName::new(None, ns!(), name.into());
        doc.mutate().set_attribute(node, name, value);
    }

    #[test]
    fn slots_display_the_children_of_the_host() {
        let mut doc = BaseDocument::new(DocumentConfig::default());
        let [host, first, second] = ["div", "b", "i"].map(|name| element(&mut doc, name));
        doc.mutate().append_children(host, &[first, second]);
        attribute(&mut doc, first, "slot", "x");

        let root = doc.attach_shadow(host, false);
        let [named, rest, fallback] = ["slot", "slot", "u"].map(|name| element(&mut doc, name));
        attribute(&mut doc, named, "name", "x");
        doc.mutate().append_children(rest, &[fallback]);
        doc.mutate().append_children(root, &[named, rest]);

        // Scripts see the children where they were.
        assert_eq!(doc.nodes[host].dom_children(), [first, second]);
        assert_eq!(doc.nodes[first].dom_parent(), Some(host));
        assert_eq!(doc.nodes[rest].dom_children(), [fallback]);
        // They are displayed in the slots.
        assert_eq!(doc.nodes[host].children[..], [named, rest]);
        assert_eq!(doc.nodes[named].children[..], [first]);
        assert_eq!(doc.nodes[rest].children[..], [second]);
        assert_eq!(doc.nodes[fallback].parent, None);

        attribute(&mut doc, second, "slot", "x");
        assert_eq!(doc.nodes[named].assigned_nodes(), [first, second]);
        assert_eq!(doc.nodes[rest].children[..], [fallback]);

        doc.mutate().remove_node(first);
        assert_eq!(doc.nodes[named].children[..], [second]);
        assert_eq!(doc.nodes[host].dom_children(), [second]);
    }

    #[test]
    fn events_show_outsiders_the_host() {
        let mut doc = BaseDocument::new(DocumentConfig::default());
        let [outer, host, inner] = ["p", "div", "b"].map(|name| element(&mut doc, name));
        doc.mutate().append_children(outer, &[host]);
        let root = doc.attach_shadow(host, false);
        doc.mutate().append_children(root, &[inner]);
        let (path, stays_inside) = doc.event_path(&[inner, host, outer], true);
        assert_eq!(
            path,
            [(inner, inner), (root, inner), (host, host), (outer, host)]
        );
        assert!(!stays_inside);
        let (path, stays_inside) = doc.event_path(&[inner, host, outer], false);
        assert_eq!(path, [(inner, inner), (root, inner)]);
        assert!(stays_inside);
    }
}
