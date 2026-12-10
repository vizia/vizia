use crate::animation::{AnimationState, Interpolator};
use crate::prelude::*;
use hashbrown::HashMap;
use vizia_storage::{SparseSet, SparseSetGeneric, SparseSetIndex};

const INDEX_MASK: u32 = u32::MAX / 4;
const INLINE_MASK: u32 = 1 << 31;
const INHERITED_MASK: u32 = 1 << 30;

/// Represents an index that can either be used to retrieve inline or shared data
///
/// Since inline data will override shared data, this allows the same index to be used
/// with a flag to indicate which data the index refers to.
/// The first bit of the u32 internal value is used to signify if the data index
/// refers to shared (default) or inline data:
/// - 0 - shared
/// - 1 - inline
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct DataIndex(u32);

impl DataIndex {
    /// Create a new data index with the first bit set to 1, indicating that
    /// the index refers to inline data.
    pub fn inline(index: usize) -> Self {
        assert!((index as u32) < INDEX_MASK);
        let value = (index as u32) | INLINE_MASK;
        Self(value)
    }

    pub fn inherited(self) -> Self {
        let value = self.0;
        Self(value | INHERITED_MASK)
    }

    /// Create a new data index with the first bit set to 0, indicating that
    /// the index refers to shared data.
    pub fn shared(index: usize) -> Self {
        assert!((index as u32) < INDEX_MASK);
        Self(index as u32)
    }

    /// Retrieve the inline or shared data index.
    pub fn index(&self) -> usize {
        (self.0 & INDEX_MASK) as usize
    }

    /// Returns true if the data index refers to inline data.
    pub fn is_inline(&self) -> bool {
        (self.0 & INLINE_MASK).rotate_left(1) != 0
    }

    /// Returns true if the data index refers to an inherited value
    pub fn is_inherited(&self) -> bool {
        (self.0 & INHERITED_MASK).rotate_left(2) != 0
    }

    /// Create a null data index.
    ///
    /// A null data index is used to signify that the index refers to no data.
    pub fn null() -> Self {
        Self(u32::MAX >> 1)
    }
}

impl std::fmt::Debug for DataIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_inline() {
            write!(f, "Inline: {}", self.index())
        } else {
            write!(f, "Shared: {}", self.index())
        }
    }
}

/// An Index is used by the AnimatableSet and contains a data index and an animation index.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct InlineIndex {
    data_index: DataIndex,
    anim_index: u32,
    /// The ancestor whose animation an entity without a value of its own inherits. Its own
    /// animation index is read when resolving, so the entity shows the same animation state and
    /// returns to its inherited value when that animation ends.
    anim_source: u32,
}

impl Default for InlineIndex {
    fn default() -> Self {
        InlineIndex { data_index: DataIndex::null(), anim_index: u32::MAX, anim_source: u32::MAX }
    }
}

impl SparseSetIndex for InlineIndex {
    fn new(index: usize) -> Self {
        InlineIndex {
            data_index: DataIndex::inline(index),
            anim_index: u32::MAX,
            anim_source: u32::MAX,
        }
    }

    fn null() -> Self {
        Self::default()
    }

    fn index(&self) -> usize {
        self.data_index.index()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SharedIndex {
    data_index: u32,
    animation: Animation,
}

impl Default for SharedIndex {
    fn default() -> Self {
        SharedIndex { data_index: u32::MAX, animation: Animation::null() }
    }
}

impl SparseSetIndex for SharedIndex {
    fn new(index: usize) -> Self {
        SharedIndex { data_index: index as u32, animation: Animation::null() }
    }

    fn null() -> Self {
        Self::default()
    }

    fn index(&self) -> usize {
        self.data_index as usize
    }
}

#[derive(Debug)]
pub(crate) struct SharedData<T> {
    pub variable_name_hash: u64,
    pub fallback: Option<T>,
    pub value: T,
}

/// Animatable set is used for storing inline and shared data for entities as well as definitions for
/// animations, which can be played for entities, and transitions, which play when an entity matches a new shared style
/// rule which defines a trnasition.
///
/// Animations are moved from animations to active_animations when played. This allows the active
/// animations to be quickly iterated to update the value.
#[derive(Default, Debug)]
pub(crate) struct AnimatableVarSet<T: Interpolator> {
    /// Shared data determined by style rules
    pub(crate) shared_data: SparseSetGeneric<SharedIndex, SharedData<T>>,
    /// Inline data defined on specific entities
    pub(crate) inline_data: SparseSetGeneric<InlineIndex, T>,
    /// Animation descriptions
    animations: SparseSet<AnimationState<T>>,
    /// Animations which are currently playing
    active_animations: Vec<AnimationState<T>>,
    /// Whether any entity may inherit an animation, so that removing an animation has inheritors
    /// to look for.
    inherits_animations: bool,
}

impl<T> AnimatableVarSet<T>
where
    T: 'static + Default + Clone + Interpolator + PartialEq + std::fmt::Debug,
{
    /// Insert an inline value for an entity.
    pub fn insert(&mut self, entity: Entity, value: T) {
        if self.inline_data.contains(entity) {
            self.inline_data.insert(entity, value);
            return;
        }

        super::bump_inline_structure_generation();
        // A new value resets the entity's index, which must keep any animation playing on it.
        let anim_index =
            self.inline_data.sparse.get(entity.index()).map_or(u32::MAX, |index| index.anim_index);
        self.inline_data.insert(entity, value);
        self.inline_data.sparse[entity.index()].anim_index = anim_index;
    }

    /// Returns the data an entity is linked to, which can be restored with [`restore_data_index`](Self::restore_data_index).
    pub(crate) fn data_index(&self, entity: Entity) -> Option<DataIndex> {
        self.inline_data.sparse.get(entity.index()).map(|index| index.data_index)
    }

    /// Links an entity back to shared data after a temporary inline value was removed.
    ///
    /// Without the link a following change of rule has no previous rule to transition from, so it would
    /// not be animated.
    pub(crate) fn restore_data_index(&mut self, entity: Entity, data_index: DataIndex) {
        if !data_index.is_inline()
            && let Some(index) = self.inline_data.sparse.get_mut(entity.index())
            && !index.data_index.is_inline()
        {
            index.data_index = data_index;
        }
    }

    /// Remove an entity and any inline data.
    pub fn remove(&mut self, entity: Entity) -> Option<T> {
        let entity_index = entity.index();

        if entity_index < self.inline_data.sparse.len() {
            super::bump_inline_structure_generation();
            let active_anim_index = self.inline_data.sparse[entity_index].anim_index as usize;

            // The entity's animation ends with it, and the next tick removes the finished state.
            // Nothing keeps referring to the entity, so it is neither re-indexed nor reported.
            if active_anim_index < self.active_animations.len() {
                let anim_state = &mut self.active_animations[active_anim_index];
                anim_state.t = 1.0;
                anim_state.entities.remove(&entity);
                self.inline_data.sparse[entity_index].anim_index = u32::MAX;
            }

            let data_index = self.inline_data.sparse[entity_index].data_index;
            if data_index.is_inline() && !data_index.is_inherited() {
                // Removal moves the last value into the freed slot and gives its entity the removed
                // entity's index, which must keep the animation fields of the moved entity.
                let moved = self.inline_data.dense.last().map(|entry| entry.key.index());
                let moved_index = moved.map(|moved| self.inline_data.sparse[moved]);
                let value = self.inline_data.remove(entity);
                if let (Some(moved), Some(moved_index)) = (moved, moved_index)
                    && moved != entity_index
                {
                    self.inline_data.sparse[moved].anim_index = moved_index.anim_index;
                    self.inline_data.sparse[moved].anim_source = moved_index.anim_source;
                }
                value
            } else {
                self.inline_data.sparse[entity_index] = InlineIndex::null();
                None
            }
        } else {
            None
        }
    }

    /// Returns true if the data index refers to a value set on the entity itself, rather than one
    /// it inherits.
    fn is_explicit(&self, data_index: DataIndex) -> bool {
        !data_index.is_inherited()
            && if data_index.is_inline() {
                data_index.index() < self.inline_data.dense.len()
            } else {
                data_index.index() < self.shared_data.dense.len()
            }
    }

    /// Returns the index of the active animation that determines the value of the entity: its own,
    /// or that of the ancestor it inherits from.
    fn active_animation_index(&self, entity_index: usize) -> Option<usize> {
        let sparse_index = self.inline_data.sparse.get(entity_index)?;
        let own = sparse_index.anim_index as usize;
        if own < self.active_animations.len() {
            return Some(own);
        }
        let source = self.inline_data.sparse.get(sparse_index.anim_source as usize)?;
        let inherited = source.anim_index as usize;
        (inherited < self.active_animations.len()).then_some(inherited)
    }

    /// Point an entity without a value of its own at the animation of its parent, or at the
    /// animation the parent itself inherits.
    fn inherit_animation(&mut self, entity: Entity, parent: Entity) -> bool {
        let entity_index = entity.index();
        let parent_index = parent.index();

        let source = match self.inline_data.sparse.get(parent_index) {
            Some(parent_sparse_index)
                if (parent_sparse_index.anim_index as usize) < self.active_animations.len() =>
            {
                parent_index as u32
            }
            Some(parent_sparse_index) => parent_sparse_index.anim_source,
            None => u32::MAX,
        };

        if entity_index >= self.inline_data.sparse.len() {
            if source == u32::MAX {
                return false;
            }
            self.inline_data.sparse.resize(entity_index + 1, InlineIndex::null());
        }

        let entity_sparse_index = self.inline_data.sparse[entity_index];
        let source =
            if self.is_explicit(entity_sparse_index.data_index) { u32::MAX } else { source };
        if entity_sparse_index.anim_source == source {
            return false;
        }

        self.inline_data.sparse[entity_index].anim_source = source;
        self.inherits_animations |= source != u32::MAX;
        true
    }

    /// Inherit inline data, and any animation of the parent, from a parent entity.
    pub fn inherit_inline(&mut self, entity: Entity, parent: Entity) -> bool {
        let data_changed = self.inherit_inline_data(entity, parent);
        self.inherit_animation(entity, parent) | data_changed
    }

    fn inherit_inline_data(&mut self, entity: Entity, parent: Entity) -> bool {
        let entity_index = entity.index();
        let parent_index = parent.index();

        if parent_index < self.inline_data.sparse.len() {
            let parent_sparse_index = self.inline_data.sparse[parent_index];

            if parent_sparse_index.data_index.is_inline()
                && parent_sparse_index.data_index.index() < self.inline_data.dense.len()
            {
                if entity_index >= self.inline_data.sparse.len() {
                    self.inline_data.sparse.resize(entity_index + 1, InlineIndex::null());
                }

                let entity_sparse_index = self.inline_data.sparse[entity_index];

                let current = entity_sparse_index.data_index;
                let inherited =
                    DataIndex::inline(parent_sparse_index.data_index.index()).inherited();
                if !self.is_explicit(current) && current != inherited {
                    self.inline_data.sparse[entity_index].data_index = inherited;
                    return true;
                }
            }
        }

        false
    }

    /// Inherit shared data, and any animation of the parent, from a parent entity.
    pub fn inherit_shared(&mut self, entity: Entity, parent: Entity) -> bool {
        let data_changed = self.inherit_shared_data(entity, parent);
        self.inherit_animation(entity, parent) | data_changed
    }

    fn inherit_shared_data(&mut self, entity: Entity, parent: Entity) -> bool {
        let entity_index = entity.index();
        let parent_index = parent.index();

        if parent_index < self.inline_data.sparse.len() {
            let parent_sparse_index = self.inline_data.sparse[parent_index];

            if !parent_sparse_index.data_index.is_inline()
                && parent_sparse_index.data_index.index() < self.shared_data.dense.len()
            {
                if entity_index >= self.inline_data.sparse.len() {
                    self.inline_data.sparse.resize(entity_index + 1, InlineIndex::null());
                }

                let entity_sparse_index = self.inline_data.sparse[entity_index];

                if !entity_sparse_index.data_index.is_inline()
                    && self.inline_data.sparse[entity_index].data_index.index()
                        != parent_sparse_index.data_index.index()
                {
                    // Only the data index changes, preserving any active animation (e.g. a reverse
                    // transition that was just started before inheritance runs).
                    if entity_sparse_index.data_index.index() < self.shared_data.dense.len() {
                        if entity_sparse_index.data_index.is_inherited() {
                            self.inline_data.sparse[entity_index].data_index =
                                DataIndex::shared(parent_sparse_index.data_index.index())
                                    .inherited();
                            return true;
                        }
                    } else {
                        if !entity_sparse_index.data_index.is_inline() {
                            self.inline_data.sparse[entity_index].data_index =
                                DataIndex::shared(parent_sparse_index.data_index.index())
                                    .inherited();
                        }
                        return true;
                    }
                }
            }
        }

        false
    }

    /// Inserts an animation
    ///
    /// Animations exist separately to inline (entity) data and shared (rule) data.
    /// Playing an aimation for a particular entity will clone the animation state to the
    /// active animations and then link the entity to it.
    pub(crate) fn insert_animation(
        &mut self,
        animation: Animation,
        animation_description: AnimationState<T>,
    ) {
        self.animations.insert(animation, animation_description);
    }

    pub(crate) fn insert_rule(&mut self, rule: Rule, value: T) {
        self.shared_data
            .insert(rule, SharedData { variable_name_hash: u64::MAX, fallback: None, value });
    }

    pub(crate) fn insert_variable_rule(
        &mut self,
        rule: Rule,
        variable_name_hash: u64,
        fallback: Option<T>,
    ) {
        self.shared_data
            .insert(rule, SharedData { variable_name_hash, fallback, value: T::default() });
    }

    // pub(crate) fn remove_rule(&mut self, rule: Rule) -> Option<T> {
    //     self.shared_data.remove(rule)
    // }

    /// Inserts a transition for a given rule
    ///
    /// Transitions are animations which are defined for a particular rule. When an entity is linked to
    /// a rule any transition associated with that rule will play for that entity.
    ///
    pub(crate) fn insert_transition(&mut self, rule: Rule, animation: Animation) {
        // Check if the rule exists
        if self.shared_data.contains(rule) && self.animations.contains(animation) {
            self.shared_data.sparse[rule.index()].animation = animation;
        }
    }

    /// Play an animation for a given entity.
    ///
    /// The new state starts when it is played (see `AnimationState::play`), so `_start_time` is
    /// not used.
    pub(crate) fn play_animation(
        &mut self,
        entity: Entity,
        animation: Animation,
        _start_time: Instant,
        duration: Duration,
        delay: Duration,
    ) {
        let entity_index = entity.index();

        if !self.animations.contains(animation) {
            return;
        }

        // If there is no inline or shared data for the entity then add the entity as animation only
        if entity_index >= self.inline_data.sparse.len() {
            self.inline_data.sparse.resize(entity_index + 1, InlineIndex::null());
        }

        if entity_index < self.inline_data.sparse.len() {
            // The new state replaces the one playing, including when it is the same animation
            // being restarted, so the entity is only ever listed by the state it is playing.
            let active_anim_index = self.inline_data.sparse[entity_index].anim_index as usize;
            if active_anim_index < self.active_animations.len() {
                let anim_state = &mut self.active_animations[active_anim_index];
                anim_state.output = Some(
                    self.animations
                        .get(animation)
                        .cloned()
                        .unwrap()
                        .keyframes
                        .first()
                        .unwrap()
                        .value
                        .clone(),
                );
                anim_state.entities.remove(&entity);
            }

            // Safe to unwrap because already checked that the animation exists
            let mut anim_state = self.animations.get(animation).cloned().unwrap();
            anim_state.duration = duration;
            anim_state.id = animation;
            anim_state.delay = delay;
            anim_state.dt = delay.as_secs_f32() / duration.as_secs_f32();
            anim_state.output = Some(
                self.animations
                    .get(animation)
                    .cloned()
                    .unwrap()
                    .keyframes
                    .first()
                    .unwrap()
                    .value
                    .clone(),
            );
            anim_state.play(entity);
            self.inline_data.sparse[entity_index].anim_index = self.active_animations.len() as u32;
            self.active_animations.push(anim_state);
        }
    }

    /// Tick the animation for the given time and return a list of entities which have been animated,
    /// including those whose finished animation this tick removes.
    pub fn tick(&mut self, time: Instant) -> Vec<Entity> {
        let mut entities = self.remove_innactive_animations();

        if self.has_animations() {
            for state in self.active_animations.iter_mut() {
                // If the animation is already finished then skip
                if state.t == 1.0 {
                    continue;
                }

                if state.keyframes.len() == 1 {
                    state.output = Some(state.keyframes[0].value.clone());
                    continue;
                }

                let elapsed_time = time.duration_since(state.start_time);
                let mut normalised_time =
                    (elapsed_time.as_secs_f32() / state.duration.as_secs_f32()) - state.dt;

                normalised_time = normalised_time.clamp(0.0, 1.0);

                let mut i = 0;
                while i < state.keyframes.len() - 1 && state.keyframes[i + 1].time < normalised_time
                {
                    i += 1;
                }
                let start = &state.keyframes[i];
                let end = &state.keyframes[i + 1];

                let normalised_elapsed_time =
                    (normalised_time - start.time) / (end.time - start.time);

                state.t = normalised_time;

                let timing_t = start.timing_function.value(normalised_elapsed_time);
                state.output = Some(T::interpolate(&start.value, &end.value, timing_t));
            }

            entities.extend(self.active_animations.iter().flat_map(|state| state.entities.clone()));
        }

        entities
    }

    // Returns true if the given entity is linked to an active animation
    // pub fn is_animating(&self, entity: Entity) -> bool {
    //     let entity_index = entity.index();
    //     if entity_index < self.inline_data.sparse.len() {
    //         let anim_index = self.inline_data.sparse[entity_index].anim_index as usize;
    //         if anim_index < self.active_animations.len() {
    //             return true;
    //         }
    //     }

    //     false
    // }

    /// Returns a reference to the active animations.
    pub(crate) fn get_active_animations(&mut self) -> Option<&Vec<AnimationState<T>>> {
        Some(&self.active_animations)
    }

    /// Stop an active animation for the given entity.
    pub(crate) fn stop_animation(&mut self, entity: Entity, animation: Animation) {
        let entity_index = entity.index();

        if entity_index < self.inline_data.sparse.len() {
            let active_anim_index = self.inline_data.sparse[entity_index].anim_index as usize;
            if active_anim_index < self.active_animations.len()
                && self.active_animations[active_anim_index].id == animation
            {
                self.active_animations[active_anim_index].entities.remove(&entity);
                self.inline_data.sparse[entity_index].anim_index = u32::MAX;
                self.release_inherited_animations(&[entity]);
            }
        }
    }

    /// Remove any inactive animations from the active animations list, returning the entities
    /// that stopped animating.
    pub fn remove_innactive_animations(&mut self) -> Vec<Entity> {
        // Create a list of finished animations
        let inactive: Vec<AnimationState<T>> = self
            .active_animations
            .iter()
            .filter(|e| e.t == 1.0 && !e.persistent)
            .cloned()
            .collect();

        // Remove inactive animation states from active animations list
        // Retains persistent animations
        self.active_animations.retain(|e| e.t < 1.0 || e.persistent);

        for state in inactive.iter() {
            for entity in state.entities.iter() {
                self.inline_data.sparse[entity.index()].anim_index = u32::MAX;
            }
        }

        for (index, state) in self.active_animations.iter().enumerate() {
            for entity in state.entities.iter() {
                self.inline_data.sparse[entity.index()].anim_index = index as u32;
            }
        }

        // An entity can still be animating through another state.
        let released = inactive
            .iter()
            .flat_map(|state| state.entities.iter().copied())
            .filter(|entity| {
                self.inline_data.sparse[entity.index()].anim_index as usize
                    >= self.active_animations.len()
            })
            .collect::<Vec<_>>();
        if !released.is_empty() {
            self.release_inherited_animations(&released);
        }
        released
    }

    /// Points the entities that inherit an animation from one of the given entities, which have
    /// stopped animating, at the animation those entities inherit themselves, if any.
    ///
    /// One pass over the entities of this store, with a binary search of the released entities
    /// for each entity that inherits an animation. Skipped while no entity inherits one.
    fn release_inherited_animations(&mut self, released: &[Entity]) {
        if !self.inherits_animations {
            return;
        }

        let mut released = released.iter().map(|entity| entity.index() as u32).collect::<Vec<_>>();
        released.sort_unstable();
        let is_released = |source: u32| released.binary_search(&source).is_ok();

        let mut inherits_animations = false;
        for entity_index in 0..self.inline_data.sparse.len() {
            let mut source = self.inline_data.sparse[entity_index].anim_source;
            if source == u32::MAX {
                continue;
            }
            // Sources point at ancestors, so following them past ancestors that stopped at the
            // same time ends within as many hops as there are released entities.
            for _ in 0..released.len() {
                if !is_released(source) {
                    break;
                }
                source = self
                    .inline_data
                    .sparse
                    .get(source as usize)
                    .map_or(u32::MAX, |sparse_index| sparse_index.anim_source);
            }
            self.inline_data.sparse[entity_index].anim_source = source;
            inherits_animations |= source != u32::MAX;
        }
        self.inherits_animations = inherits_animations;
    }

    /// Returns true if there are any active animations.
    pub fn has_animations(&self) -> bool {
        for state in self.active_animations.iter() {
            if state.t < 1.0 {
                return true;
            }
        }

        false
    }

    /// Returns true if the given entity is linked to an active animation.
    pub fn has_active_animation(&self, entity: Entity, animation: Animation) -> bool {
        let entity_index = entity.index();
        if entity_index < self.inline_data.sparse.len() {
            let anim_index = self.inline_data.sparse[entity_index].anim_index as usize;
            if anim_index < self.active_animations.len()
                && self.active_animations[anim_index].id == animation
            {
                return true;
            }
        }

        false
    }

    // Returns a reference to any inline data on the entity if it exists.
    // pub fn get_inline(&self, entity: Entity) -> Option<&T> {
    //     let entity_index = entity.index();
    //     if entity_index < self.inline_data.sparse.len() {
    //         let data_index = self.inline_data.sparse[entity_index].data_index;
    //         if data_index.is_inline() {
    //             return self.inline_data.get(entity);
    //         }
    //     }

    //     None
    // }

    /// Returns a mutable reference to any inline data on the entity if it exists.
    pub fn get_inline_mut(&mut self, entity: Entity) -> Option<&mut T> {
        let entity_index = entity.index();
        if entity_index < self.inline_data.sparse.len() {
            let data_index = self.inline_data.sparse[entity_index].data_index;
            if data_index.is_inline() {
                return self.inline_data.get_mut(entity);
            }
        }

        None
    }

    pub(crate) fn get_animation_mut(
        &mut self,
        animation: Animation,
    ) -> Option<&mut AnimationState<T>> {
        self.animations.get_mut(animation)
    }

    /// Get the animated, inline, or shared data value from the storage.
    pub fn get(&self, entity: Entity) -> Option<&T> {
        let entity_index = entity.index();
        if entity_index < self.inline_data.sparse.len() {
            // Animations override inline and shared styling
            if let Some(animation_index) = self.active_animation_index(entity_index) {
                return self.active_animations[animation_index].get_output();
            }

            let data_index = self.inline_data.sparse[entity_index].data_index;
            if data_index.is_inline() {
                if data_index.index() < self.inline_data.dense.len() {
                    return Some(&self.inline_data.dense[data_index.index()].value);
                }
            } else if data_index.index() < self.shared_data.dense.len() {
                return Some(&self.shared_data.dense[data_index.index()].value.value);
            }
        }

        None
    }

    pub(crate) fn get_with_variables(
        &self,
        entity: Entity,
        variables: &HashMap<u64, AnimatableVarSet<T>>,
    ) -> Option<T> {
        let entity_index = entity.index();
        if entity_index < self.inline_data.sparse.len() {
            let data_index = self.inline_data.sparse[entity_index].data_index;
            let idx = data_index.index();
            if !data_index.is_inline() && idx < self.shared_data.dense.len() {
                if self.shared_data.dense[data_index.index()].value.variable_name_hash != u64::MAX {
                    let shared = &self.shared_data.dense[data_index.index()].value;
                    if let Some(prop) = variables.get(&shared.variable_name_hash) {
                        return prop
                            .get_with_variables(entity, variables)
                            .or_else(|| shared.fallback.clone());
                    }
                    return shared.fallback.clone();
                } else {
                    return Some(self.shared_data.dense[data_index.index()].value.value.clone());
                }
            }
        }

        None
    }

    /// Get the current value for an entity, dynamically resolving any variable reference.
    ///
    /// Unlike `get()`, this follows the stored variable hash at draw time so that an
    /// animating custom property (e.g. `--my-color`) is visible to any property that
    /// references it via `var(--my-color)`.
    pub fn get_resolved(
        &self,
        entity: Entity,
        variables: &HashMap<u64, AnimatableVarSet<T>>,
    ) -> Option<T> {
        let entity_index = entity.index();
        if entity_index < self.inline_data.sparse.len() {
            // An active animation on this property itself, or the one it inherits, takes priority.
            if let Some(animation_index) = self.active_animation_index(entity_index) {
                return self.active_animations[animation_index].get_output().cloned();
            }

            let data_index = self.inline_data.sparse[entity_index].data_index;
            if data_index.is_inline() {
                if data_index.index() < self.inline_data.dense.len() {
                    return Some(self.inline_data.dense[data_index.index()].value.clone());
                }
            } else if data_index.index() < self.shared_data.dense.len() {
                let shared = &self.shared_data.dense[data_index.index()].value;
                if shared.variable_name_hash != u64::MAX {
                    // Property references a CSS variable — resolve dynamically so that
                    // an in-progress animation on the variable is picked up every frame.
                    if let Some(var_store) = variables.get(&shared.variable_name_hash) {
                        return var_store
                            .get_resolved(entity, variables)
                            .or_else(|| shared.fallback.clone());
                    }
                    return shared.fallback.clone();
                } else {
                    return Some(shared.value.clone());
                }
            }
        }

        None
    }

    /// Link an entity to some shared data.
    pub(crate) fn link(
        &mut self,
        entity: Entity,
        rules: &[(Rule, u32)],
        variables: &HashMap<u64, AnimatableVarSet<T>>,
    ) -> bool {
        let entity_index = entity.index();

        // Check if the entity already has some data
        if entity_index < self.inline_data.sparse.len() {
            let data_index = self.inline_data.sparse[entity_index].data_index;
            // If the data is inline then skip linking as inline data overrides shared data
            if data_index.is_inline() && !data_index.is_inherited() {
                return false;
            }
        }

        // Loop through matched rules and link to the first valid rule
        for (rule, _) in rules {
            if let Some(shared_data) = self.shared_data.get_mut(*rule)
                && shared_data.variable_name_hash != u64::MAX
                && let Some(prop) = variables.get(&shared_data.variable_name_hash)
                && let Some(data) = prop.get_with_variables(entity, variables)
            {
                shared_data.value = data;
            }

            if let Some(shared_data_index) = self.shared_data.dense_idx(*rule) {
                // If the entity doesn't have any previous shared data then create space for it
                if entity_index >= self.inline_data.sparse.len() {
                    self.inline_data.sparse.resize(entity_index + 1, InlineIndex::null());
                }

                // Get the animation state index of any animations (transitions) defined for the rule
                let rule_animation = shared_data_index.animation;

                //if let Some(transition_state) = self.animations.get_mut(rule_animation) {
                let entity_anim_index = self.inline_data.sparse[entity_index].anim_index as usize;
                if entity_anim_index < self.active_animations.len() {
                    // Already animating
                    let current_value = self.get(entity).cloned().unwrap_or_default();
                    let current_anim_state = &mut self.active_animations[entity_anim_index];
                    let rule_data_index = shared_data_index.data_index as usize;

                    if current_anim_state.is_transition() {
                        // Skip if the transition hasn't changed
                        if current_anim_state.to_rule != rule_data_index {
                            if rule_data_index == current_anim_state.from_rule {
                                // Transitioning back to previous rule
                                current_anim_state.from_rule = current_anim_state.to_rule;
                                current_anim_state.to_rule = rule_data_index;
                                current_anim_state.keyframes.first_mut().unwrap().value =
                                    self.shared_data.dense[current_anim_state.from_rule]
                                        .value
                                        .value
                                        .clone();

                                current_anim_state.keyframes.last_mut().unwrap().value =
                                    self.shared_data.dense[current_anim_state.to_rule]
                                        .value
                                        .value
                                        .clone();

                                current_anim_state.dt = current_anim_state.t - 1.0;
                                current_anim_state.start_time = Instant::now();
                            } else {
                                // Transitioning to new rule
                                current_anim_state.to_rule = rule_data_index;
                                current_anim_state.keyframes.first_mut().unwrap().value =
                                    current_value;
                                current_anim_state.keyframes.last_mut().unwrap().value =
                                    self.shared_data.dense[current_anim_state.to_rule]
                                        .value
                                        .value
                                        .clone();
                                current_anim_state.t = 0.0;
                                current_anim_state.start_time = Instant::now();
                            }
                        }
                    }
                } else if let Some(transition_state) = self.animations.get_mut(rule_animation) {
                    // Safe to unwrap because already checked that the rule exists
                    let end = self.shared_data.get(*rule).unwrap();

                    let entity_data_index = self.inline_data.sparse[entity_index].data_index;

                    if !entity_data_index.is_inline()
                        && entity_data_index.index() < self.shared_data.dense.len()
                    {
                        // Resolve the start value dynamically so that a stale baked value
                        // is not used when only a CSS variable changed since the last link.
                        let start_data = {
                            let shared = &self.shared_data.dense[entity_data_index.index()].value;
                            if shared.variable_name_hash != u64::MAX {
                                if let Some(var_store) = variables.get(&shared.variable_name_hash) {
                                    var_store
                                        .get_resolved(entity, variables)
                                        .unwrap_or_else(|| shared.value.clone())
                                } else {
                                    shared.fallback.clone().unwrap_or_else(|| shared.value.clone())
                                }
                            } else {
                                shared.value.clone()
                            }
                        };
                        transition_state.keyframes.first_mut().unwrap().value = start_data;
                    } else {
                        transition_state.keyframes.first_mut().unwrap().value = end.value.clone();
                    }

                    transition_state.keyframes.last_mut().unwrap().value = end.value.clone();
                    transition_state.from_rule =
                        self.inline_data.sparse[entity_index].data_index.index();
                    transition_state.to_rule = shared_data_index.index();

                    let duration = transition_state.duration;
                    let delay = transition_state.delay;

                    if transition_state.from_rule != DataIndex::null().index()
                        && transition_state.from_rule != transition_state.to_rule
                    {
                        self.play_animation(
                            entity,
                            rule_animation,
                            Instant::now(),
                            duration,
                            delay,
                        );
                    }
                } else {
                    // No transition on the arriving rule — nothing to animate forward.
                }
                //}

                // if let Some(shared_data) = self.shared_data.get_mut(*rule) {
                //     if shared_data.variable_name_hash != u64::MAX {
                //         if let Some(prop) = variables.get(&shared_data.variable_name_hash) {
                //             if let Some(data) = prop.get_with_variables(entity, variables) {
                //                 shared_data.value = data;
                //             }
                //         }
                //     }
                // }

                let data_index = self.inline_data.sparse[entity_index].data_index;

                // Already linked
                if !data_index.is_inline()
                    && !data_index.is_inherited()
                    && data_index.index() == shared_data_index.index()
                {
                    return false;
                }

                self.inline_data.sparse[entity_index].data_index =
                    DataIndex::shared(shared_data_index.index());

                return true;
            }
        }

        // No matching rules — entity is leaving whatever rule it was linked to.
        if entity_index < self.inline_data.sparse.len() {
            let data_index = self.inline_data.sparse[entity_index].data_index;
            if !data_index.is_inline()
                && !data_index.is_inherited()
                && data_index != DataIndex::null()
            {
                let current_dense_idx = data_index.index();
                if current_dense_idx < self.shared_data.dense.len() {
                    let entity_anim_index =
                        self.inline_data.sparse[entity_index].anim_index as usize;

                    if entity_anim_index < self.active_animations.len() {
                        // Mid-animation: reverse the active state in-place so the
                        // transition picks up from the current visual position.
                        let current_value = self.get(entity).cloned().unwrap_or_default();
                        let current_anim = &mut self.active_animations[entity_anim_index];
                        if current_anim.is_transition() {
                            let reverse_to = current_anim.from_rule;
                            if reverse_to < self.shared_data.dense.len() {
                                current_anim.from_rule = current_anim.to_rule;
                                current_anim.to_rule = reverse_to;
                                current_anim.keyframes.first_mut().unwrap().value = current_value;
                                current_anim.keyframes.last_mut().unwrap().value =
                                    self.shared_data.dense[reverse_to].value.value.clone();
                                current_anim.dt = current_anim.t - 1.0;
                                current_anim.start_time = Instant::now();
                            }
                        }
                    } else {
                        // Animation completed — start a fresh reverse transition using the
                        // template animation stored on the departing (hover) rule, but only
                        // if that rule actually defined a transition for this property.
                        if let Some(departing_anim) = self
                            .shared_data
                            .sparse
                            .iter()
                            .find(|si| si.index() == current_dense_idx && !si.animation.is_null())
                            .map(|si| si.animation)
                            && let Some(transition_state) = self.animations.get_mut(departing_anim)
                        {
                            let prev_rule = transition_state.from_rule;
                            if prev_rule < self.shared_data.dense.len() {
                                let start_value =
                                    self.shared_data.dense[current_dense_idx].value.value.clone();
                                let end_value =
                                    self.shared_data.dense[prev_rule].value.value.clone();
                                transition_state.keyframes.first_mut().unwrap().value = start_value;
                                transition_state.keyframes.last_mut().unwrap().value = end_value;
                                transition_state.from_rule = current_dense_idx;
                                transition_state.to_rule = prev_rule;
                                let duration = transition_state.duration;
                                let delay = transition_state.delay;
                                if transition_state.from_rule != transition_state.to_rule {
                                    self.play_animation(
                                        entity,
                                        departing_anim,
                                        Instant::now(),
                                        duration,
                                        delay,
                                    );
                                }
                            }
                        }
                    }
                }

                self.inline_data.sparse[entity_index].data_index = DataIndex::null();
                return true;
            }
        }

        false
    }

    /// Link an entity to some shared data, using a pre-resolved variable snapshot.
    ///
    /// This is identical to [`link`] except that, instead of accepting the live
    /// `HashMap<u64, AnimatableVarSet<T>>` (which would require removing `self`
    /// from the map to avoid a conflicting borrow), the caller pre-computes a
    /// `HashMap<u64, T>` snapshot via [`get_with_variables`] and passes that here.
    /// The variable-baking step then simply clones out of the snapshot.
    ///
    /// This removes the per-entity `Vec`-of-keys allocation and the
    /// remove / re-insert hashmap churn that the old pattern required.
    pub(crate) fn link_with_resolved(
        &mut self,
        entity: Entity,
        rules: &[(Rule, u32)],
        resolved_vars: &HashMap<u64, T>,
    ) -> bool {
        let entity_index = entity.index();

        // Check if the entity already has some data
        if entity_index < self.inline_data.sparse.len() {
            let data_index = self.inline_data.sparse[entity_index].data_index;
            // If the data is inline then skip linking as inline data overrides shared data
            if data_index.is_inline() && !data_index.is_inherited() {
                return false;
            }
        }

        // Loop through matched rules and link to the first valid rule
        for (rule, _) in rules {
            // Bake the resolved variable value into the shared slot, using the
            // pre-computed snapshot instead of a live map lookup.
            if let Some(shared_data) = self.shared_data.get_mut(*rule)
                && shared_data.variable_name_hash != u64::MAX
                && let Some(data) = resolved_vars.get(&shared_data.variable_name_hash)
            {
                shared_data.value = data.clone();
            }

            if let Some(shared_data_index) = self.shared_data.dense_idx(*rule) {
                // If the entity doesn't have any previous shared data then create space for it
                if entity_index >= self.inline_data.sparse.len() {
                    self.inline_data.sparse.resize(entity_index + 1, InlineIndex::null());
                }

                // Get the animation state index of any animations (transitions) defined for the rule
                let rule_animation = shared_data_index.animation;

                let entity_anim_index = self.inline_data.sparse[entity_index].anim_index as usize;
                if entity_anim_index < self.active_animations.len() {
                    // Already animating
                    let current_value = self.get(entity).cloned().unwrap_or_default();
                    let current_anim_state = &mut self.active_animations[entity_anim_index];
                    let rule_data_index = shared_data_index.data_index as usize;

                    if current_anim_state.is_transition() {
                        // Skip if the transition hasn't changed
                        if current_anim_state.to_rule != rule_data_index {
                            if rule_data_index == current_anim_state.from_rule {
                                // Transitioning back to previous rule
                                current_anim_state.from_rule = current_anim_state.to_rule;
                                current_anim_state.to_rule = rule_data_index;
                                current_anim_state.keyframes.first_mut().unwrap().value =
                                    self.shared_data.dense[current_anim_state.from_rule]
                                        .value
                                        .value
                                        .clone();

                                current_anim_state.keyframes.last_mut().unwrap().value =
                                    self.shared_data.dense[current_anim_state.to_rule]
                                        .value
                                        .value
                                        .clone();

                                current_anim_state.dt = current_anim_state.t - 1.0;
                                current_anim_state.start_time = Instant::now();
                            } else {
                                // Transitioning to new rule
                                current_anim_state.to_rule = rule_data_index;
                                current_anim_state.keyframes.first_mut().unwrap().value =
                                    current_value;
                                current_anim_state.keyframes.last_mut().unwrap().value =
                                    self.shared_data.dense[current_anim_state.to_rule]
                                        .value
                                        .value
                                        .clone();
                                current_anim_state.t = 0.0;
                                current_anim_state.start_time = Instant::now();
                            }
                        }
                    }
                } else if let Some(transition_state) = self.animations.get_mut(rule_animation) {
                    // Safe to unwrap because already checked that the rule exists
                    let end = self.shared_data.get(*rule).unwrap();

                    let entity_data_index = self.inline_data.sparse[entity_index].data_index;

                    if !entity_data_index.is_inline()
                        && entity_data_index.index() < self.shared_data.dense.len()
                    {
                        // Resolve the start value dynamically so that a stale baked value
                        // is not used when only a CSS variable changed since the last link.
                        let start_data = {
                            let shared = &self.shared_data.dense[entity_data_index.index()].value;
                            if shared.variable_name_hash != u64::MAX {
                                resolved_vars
                                    .get(&shared.variable_name_hash)
                                    .cloned()
                                    .or_else(|| shared.fallback.clone())
                                    .unwrap_or_else(|| shared.value.clone())
                            } else {
                                shared.value.clone()
                            }
                        };
                        transition_state.keyframes.first_mut().unwrap().value = start_data;
                    } else {
                        transition_state.keyframes.first_mut().unwrap().value = end.value.clone();
                    }

                    transition_state.keyframes.last_mut().unwrap().value = end.value.clone();
                    transition_state.from_rule =
                        self.inline_data.sparse[entity_index].data_index.index();
                    transition_state.to_rule = shared_data_index.index();

                    let duration = transition_state.duration;
                    let delay = transition_state.delay;

                    if transition_state.from_rule != DataIndex::null().index()
                        && transition_state.from_rule != transition_state.to_rule
                    {
                        self.play_animation(
                            entity,
                            rule_animation,
                            Instant::now(),
                            duration,
                            delay,
                        );
                    }
                } else {
                    // No transition on the arriving rule — nothing to animate forward.
                }

                let data_index = self.inline_data.sparse[entity_index].data_index;

                // Already linked
                if !data_index.is_inline()
                    && !data_index.is_inherited()
                    && data_index.index() == shared_data_index.index()
                {
                    return false;
                }

                self.inline_data.sparse[entity_index].data_index =
                    DataIndex::shared(shared_data_index.index());

                return true;
            }
        }

        // No matching rules — entity is leaving whatever rule it was linked to.
        if entity_index < self.inline_data.sparse.len() {
            let data_index = self.inline_data.sparse[entity_index].data_index;
            if !data_index.is_inline()
                && !data_index.is_inherited()
                && data_index != DataIndex::null()
            {
                let current_dense_idx = data_index.index();
                if current_dense_idx < self.shared_data.dense.len() {
                    let entity_anim_index =
                        self.inline_data.sparse[entity_index].anim_index as usize;

                    if entity_anim_index < self.active_animations.len() {
                        // Mid-animation: reverse the active state in-place so the
                        // transition picks up from the current visual position.
                        let current_value = self.get(entity).cloned().unwrap_or_default();
                        let current_anim = &mut self.active_animations[entity_anim_index];
                        if current_anim.is_transition() {
                            let reverse_to = current_anim.from_rule;
                            if reverse_to < self.shared_data.dense.len() {
                                current_anim.from_rule = current_anim.to_rule;
                                current_anim.to_rule = reverse_to;
                                current_anim.keyframes.first_mut().unwrap().value = current_value;
                                current_anim.keyframes.last_mut().unwrap().value =
                                    self.shared_data.dense[reverse_to].value.value.clone();
                                current_anim.dt = current_anim.t - 1.0;
                                current_anim.start_time = Instant::now();
                            }
                        }
                    } else {
                        // Animation completed — start a fresh reverse transition using the
                        // template animation stored on the departing (hover) rule, but only
                        // if that rule actually defined a transition for this property.
                        if let Some(departing_anim) = self
                            .shared_data
                            .sparse
                            .iter()
                            .find(|si| si.index() == current_dense_idx && !si.animation.is_null())
                            .map(|si| si.animation)
                            && let Some(transition_state) = self.animations.get_mut(departing_anim)
                        {
                            let prev_rule = transition_state.from_rule;
                            if prev_rule < self.shared_data.dense.len() {
                                let start_value =
                                    self.shared_data.dense[current_dense_idx].value.value.clone();
                                let end_value =
                                    self.shared_data.dense[prev_rule].value.value.clone();
                                transition_state.keyframes.first_mut().unwrap().value = start_value;
                                transition_state.keyframes.last_mut().unwrap().value = end_value;
                                transition_state.from_rule = current_dense_idx;
                                transition_state.to_rule = prev_rule;
                                let duration = transition_state.duration;
                                let delay = transition_state.delay;
                                if transition_state.from_rule != transition_state.to_rule {
                                    self.play_animation(
                                        entity,
                                        departing_anim,
                                        Instant::now(),
                                        duration,
                                        delay,
                                    );
                                }
                            }
                        }
                    }
                }

                self.inline_data.sparse[entity_index].data_index = DataIndex::null();
                return true;
            }
        }

        false
    }

    /// Clear all rules and animations from the storage.
    pub fn clear_rules(&mut self) {
        // Remove transitions
        for index in self.shared_data.sparse.iter() {
            let animation = index.animation;
            self.animations.remove(animation);
        }

        self.shared_data.clear();

        for index in self.inline_data.sparse.iter_mut() {
            if !index.data_index.is_inline() {
                index.data_index = DataIndex::null();
            }
        }
    }
}
