//! Works out what each register holds at every instruction before any machine code is written.

use crate::vm::{
    CodeBlock,
    opcode::{Instruction, RegisterOperand},
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;

/// What a register holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Kind {
    /// Nothing that is read again.
    Dead,
    Int,
    /// An integer known in advance.
    Whole(i32),
    Float,
    Bool,
    /// `undefined`, `null` or one certain object.
    Same(u64),
    /// Any value. It stays in the interpreter's register instead of a machine register.
    Any,
}

impl Kind {
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (a, b) if a == b => a,
            (Self::Dead, kind) | (kind, Self::Dead) => kind,
            (Self::Int | Self::Whole(_), Self::Int | Self::Whole(_)) => Self::Int,
            (Self::Int | Self::Whole(_) | Self::Float, Self::Int | Self::Whole(_) | Self::Float) => {
                Self::Float
            }
            _ => Self::Any,
        }
    }

    pub(super) fn is_int(self) -> bool {
        matches!(self, Self::Int | Self::Whole(_))
    }
}

/// The registers before an instruction.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct State {
    pub(super) kinds: Vec<Kind>,
    /// Registers whose value is also in the interpreter's register. One bit each.
    pub(super) stored: u64,
    /// Registers whose interpreter register certainly doesn't own anything. One bit each.
    pub(super) plain: u64,
}

impl State {
    fn join(&mut self, other: &Self, live: u64) -> bool {
        let before = self.clone();
        for (i, (kind, other)) in self.kinds.iter_mut().zip(&other.kinds).enumerate() {
            *kind = if live >> i & 1 == 1 { kind.join(*other) } else { Kind::Dead };
        }
        self.stored &= other.stored;
        self.plain &= other.plain;
        *self != before
    }

    pub(super) fn set(&mut self, register: u32, kind: Kind) {
        self.kinds[register as usize] = kind;
        self.stored &= !(1 << register);
        if kind == Kind::Any {
            self.stored |= 1 << register;
            self.plain &= !(1 << register);
        }
    }
}

/// How an instruction is done.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Way {
    /// Machine code for these kinds, with a result of that kind.
    Inline(Kind),
    /// The interpreter's own code for it.
    Step,
    /// The interpreter takes over from here.
    Leave,
}

/// What was wrong about an earlier version of the code, by instruction: 0 means its numbers are
/// assumed to be integers, 1 any numbers, and 2 that nothing is assumed.
pub(super) type Levels = FxHashMap<u32, u8>;

pub(super) struct Block {
    pub(super) end: u32,
    pub(super) state: State,
    pub(super) live: u64,
}

pub(super) struct Plan {
    pub(super) blocks: BTreeMap<u32, Block>,
    pub(super) live_after: FxHashMap<u32, u64>,
    /// Moves whose destination is used as an indexed receiver in the same block.
    pub(super) receiver_moves: FxHashSet<u32>,
}

pub(super) fn register(operand: RegisterOperand) -> u32 {
    u32::from(operand)
}

/// The registers an instruction reads and writes, or `None` if it isn't compiled at all.
pub(super) fn effects(instruction: &Instruction) -> Option<(u64, u64)> {
    use Instruction as I;
    let bit = |operand: &RegisterOperand| 1_u64 << register(*operand);
    Some(match instruction {
        I::StoreZero { dst }
        | I::StoreOne { dst }
        | I::StoreInt8 { dst, .. }
        | I::StoreInt16 { dst, .. }
        | I::StoreInt32 { dst, .. }
        | I::StoreFloat { dst, .. }
        | I::StoreDouble { dst, .. }
        | I::StoreNan { dst }
        | I::StorePositiveInfinity { dst }
        | I::StoreNegativeInfinity { dst }
        | I::StoreNull { dst }
        | I::StoreTrue { dst }
        | I::StoreFalse { dst }
        | I::StoreUndefined { dst }
        | I::StoreLiteral { dst, .. }
        | I::StoreEmptyObject { dst }
        | I::StoreNewArray { dst }
        | I::GetFunction { dst, .. }
        | I::GetArgument { dst, .. }
        | I::GetName { dst, .. }
        | I::GetNameGlobal { dst, .. }
        | I::GetNameOrUndefined { dst, .. }
        | I::This { dst }
        | I::PopIntoRegister { dst } => (0, bit(dst)),
        I::Move { dst, src } | I::ToPropertyKey { dst, src } => (bit(src), bit(dst)),
        I::Inc { dst, src } | I::Dec { dst, src } => (bit(src), bit(src) | bit(dst)),
        I::Add { dst, lhs, rhs }
        | I::Sub { dst, lhs, rhs }
        | I::Mul { dst, lhs, rhs }
        | I::Div { dst, lhs, rhs }
        | I::Mod { dst, lhs, rhs }
        | I::Pow { dst, lhs, rhs }
        | I::BitAnd { dst, lhs, rhs }
        | I::BitOr { dst, lhs, rhs }
        | I::BitXor { dst, lhs, rhs }
        | I::ShiftLeft { dst, lhs, rhs }
        | I::ShiftRight { dst, lhs, rhs }
        | I::UnsignedShiftRight { dst, lhs, rhs }
        | I::Eq { dst, lhs, rhs }
        | I::NotEq { dst, lhs, rhs }
        | I::StrictEq { dst, lhs, rhs }
        | I::StrictNotEq { dst, lhs, rhs }
        | I::LessThan { dst, lhs, rhs }
        | I::LessThanOrEq { dst, lhs, rhs }
        | I::GreaterThan { dst, lhs, rhs }
        | I::GreaterThanOrEq { dst, lhs, rhs }
        | I::In { dst, lhs, rhs }
        | I::InstanceOf { dst, lhs, rhs } => (bit(lhs) | bit(rhs), bit(dst)),
        I::BitNot { value }
        | I::LogicalNot { value }
        | I::Pos { value }
        | I::Neg { value }
        | I::TypeOf { value } => (bit(value), bit(value)),
        I::JumpIfTrue { value, .. }
        | I::JumpIfFalse { value, .. }
        | I::JumpIfNotUndefined { value, .. }
        | I::JumpIfNullOrUndefined { value, .. }
        | I::LogicalAnd { value, .. }
        | I::LogicalOr { value, .. }
        | I::Coalesce { value, .. } => (bit(value), 0),
        I::JumpIfNotLessThan { lhs, rhs, .. }
        | I::JumpIfNotLessThanOrEqual { lhs, rhs, .. }
        | I::JumpIfNotGreaterThan { lhs, rhs, .. }
        | I::JumpIfNotGreaterThanOrEqual { lhs, rhs, .. }
        | I::JumpIfNotEqual { lhs, rhs, .. } => (bit(lhs) | bit(rhs), 0),
        I::Jump { .. }
        | I::IncrementLoopIteration
        | I::Pop
        | I::Call { .. }
        | I::CheckReturn
        | I::Return
        | I::GetLocator { .. }
        | I::PushScope { .. }
        | I::PopEnvironment => (0, 0),
        I::PushFromRegister { src }
        | I::SetAccumulator { src }
        | I::SetName { src, .. }
        | I::SetNameByLocator { src }
        | I::PutLexicalValue { src, .. }
        | I::DefInitVar { src, .. }
        | I::ValueNotNullOrUndefined { src } => (bit(src), 0),
        I::GetLengthProperty { dst, value, .. } | I::GetPropertyByName { dst, value, .. } => {
            (bit(value), bit(dst))
        }
        I::GetPropertyByValue { dst, key, receiver, object } => {
            (bit(key) | bit(receiver) | bit(object), bit(dst))
        }
        I::SetPropertyByName { value, object, .. }
        | I::DefineOwnPropertyByName { value, object, .. } => (bit(value) | bit(object), 0),
        I::SetPropertyByValue { value, key, receiver, object } => {
            (bit(value) | bit(key) | bit(receiver) | bit(object), 0)
        }
        I::PushValueToArray { value, array } => (bit(value) | bit(array), 0),
        _ => return None,
    })
}

/// Where an instruction may go besides the next one.
pub(super) fn target(instruction: &Instruction) -> Option<u32> {
    use Instruction as I;
    match instruction {
        I::Jump { address }
        | I::JumpIfTrue { address, .. }
        | I::JumpIfFalse { address, .. }
        | I::JumpIfNotUndefined { address, .. }
        | I::JumpIfNullOrUndefined { address, .. }
        | I::LogicalAnd { address, .. }
        | I::LogicalOr { address, .. }
        | I::Coalesce { address, .. }
        | I::JumpIfNotLessThan { address, .. }
        | I::JumpIfNotLessThanOrEqual { address, .. }
        | I::JumpIfNotGreaterThan { address, .. }
        | I::JumpIfNotGreaterThanOrEqual { address, .. }
        | I::JumpIfNotEqual { address, .. } => Some(address.as_u32()),
        _ => None,
    }
}

fn ends(instruction: &Instruction) -> bool {
    matches!(instruction, Instruction::Jump { .. } | Instruction::Return)
        || effects(instruction).is_none()
}

/// Decides how to do an instruction with what its registers hold.
pub(super) fn way(instruction: &Instruction, state: &State, level: u8, framed: bool) -> Way {
    use Instruction as I;
    use Kind::{Any, Bool, Float, Int, Same, Whole};
    let other = if framed { Way::Step } else { Way::Leave };
    let kind = |operand: &RegisterOperand| state.kinds[register(*operand) as usize];
    let number = |kind: Kind| kind.is_int() || kind == Float || (kind == Any && level < 2);
    let truthy = |kind: Kind| {
        matches!(kind, Int | Whole(_) | Bool | Float | Same(super::NULL | super::UNDEFINED))
            || (framed && kind == Any)
    };
    let result = |ok: bool, kind: Kind| if ok { Way::Inline(kind) } else { other };
    let whole = |lhs: Kind, rhs: Kind| level == 0 && lhs != Float && rhs != Float;
    match instruction {
        I::StoreZero { .. } => Way::Inline(Whole(0)),
        I::StoreOne { .. } => Way::Inline(Whole(1)),
        I::StoreInt8 { value, .. } => Way::Inline(Whole(i32::from(*value))),
        I::StoreInt16 { value, .. } => Way::Inline(Whole(i32::from(*value))),
        I::StoreInt32 { value, .. } => Way::Inline(Whole(*value)),
        I::StoreFloat { .. }
        | I::StoreDouble { .. }
        | I::StoreNan { .. }
        | I::StorePositiveInfinity { .. }
        | I::StoreNegativeInfinity { .. } => Way::Inline(Float),
        I::StoreTrue { .. } | I::StoreFalse { .. } => Way::Inline(Bool),
        I::StoreNull { .. } => Way::Inline(Same(super::NULL)),
        I::StoreUndefined { .. } => Way::Inline(Same(super::UNDEFINED)),
        I::Move { src, .. } => Way::Inline(kind(src)),
        I::Add { lhs, rhs, .. } | I::Sub { lhs, rhs, .. } | I::Mul { lhs, rhs, .. } | I::Mod { lhs, rhs, .. } => {
            let (lhs, rhs) = (kind(lhs), kind(rhs));
            result(number(lhs) && number(rhs), if whole(lhs, rhs) { Int } else { Float })
        }
        I::Div { lhs, rhs, .. } => result(number(kind(lhs)) && number(kind(rhs)), Float),
        I::BitAnd { lhs, rhs, .. }
        | I::BitOr { lhs, rhs, .. }
        | I::BitXor { lhs, rhs, .. }
        | I::ShiftLeft { lhs, rhs, .. }
        | I::ShiftRight { lhs, rhs, .. } => result(number(kind(lhs)) && number(kind(rhs)), Int),
        I::UnsignedShiftRight { lhs, rhs, .. } => {
            result(number(kind(lhs)) && number(kind(rhs)), if level == 0 { Int } else { Float })
        }
        I::Inc { src, .. } | I::Dec { src, .. } => {
            result(number(kind(src)), if whole(kind(src), Int) { Int } else { Float })
        }
        I::Neg { value } => result(number(kind(value)), if whole(kind(value), Int) { Int } else { Float }),
        I::Pos { value } => result(number(kind(value)), if whole(kind(value), Int) { Int } else { Float }),
        I::BitNot { value } => result(number(kind(value)), Int),
        I::LogicalNot { value } => result(truthy(kind(value)), Bool),
        I::Eq { lhs, rhs, .. }
        | I::NotEq { lhs, rhs, .. }
        | I::StrictEq { lhs, rhs, .. }
        | I::StrictNotEq { lhs, rhs, .. }
        | I::LessThan { lhs, rhs, .. }
        | I::LessThanOrEq { lhs, rhs, .. }
        | I::GreaterThan { lhs, rhs, .. }
        | I::GreaterThanOrEq { lhs, rhs, .. } => result(number(kind(lhs)) && number(kind(rhs)), Bool),
        I::JumpIfNotLessThan { lhs, rhs, .. }
        | I::JumpIfNotLessThanOrEqual { lhs, rhs, .. }
        | I::JumpIfNotGreaterThan { lhs, rhs, .. }
        | I::JumpIfNotGreaterThanOrEqual { lhs, rhs, .. }
        | I::JumpIfNotEqual { lhs, rhs, .. } => result(number(kind(lhs)) && number(kind(rhs)), Bool),
        I::JumpIfTrue { value, .. } | I::JumpIfFalse { value, .. }
        | I::LogicalAnd { value, .. } | I::LogicalOr { value, .. } => result(truthy(kind(value)), Bool),
        I::Jump { .. } | I::IncrementLoopIteration | I::PushFromRegister { .. } | I::Pop | I::Call { .. } => {
            Way::Inline(Any)
        }
        I::PopIntoRegister { .. } if framed && level == 2 => Way::Inline(Any),
        I::PopIntoRegister { .. } | I::GetArgument { .. } if !framed || matches!(instruction, I::PopIntoRegister { .. }) => {
            match level {
                0 => Way::Inline(Int),
                1 => Way::Inline(Float),
                _ => Way::Leave,
            }
        }
        // The object is filled in by `Plan::new`, which knows the function's variables.
        I::GetName { .. } if !framed => Way::Inline(Any),
        I::SetAccumulator { .. } | I::CheckReturn | I::Return => {
            if framed { Way::Leave } else { Way::Inline(Any) }
        }
        _ if effects(instruction).is_some() => other,
        _ => Way::Leave,
    }
}

/// Changes `state` to what the registers hold after the instruction.
pub(super) fn after(
    instruction: &Instruction,
    pc: u32,
    state: &mut State,
    levels: &Levels,
    names: Option<&FxHashMap<u32, u64>>,
) {
    use Instruction as I;
    let level = levels.get(&pc).copied().unwrap_or(0);
    match (way(instruction, state, level, names.is_none()), instruction) {
        (Way::Inline(_), I::GetName { dst, .. }) => {
            let object = names.and_then(|names| names.get(&pc)).copied();
            state.set(register(*dst), object.map_or(Kind::Dead, Kind::Same));
        }
        (Way::Inline(kind), I::Inc { dst, src } | I::Dec { dst, src }) => {
            if state.kinds[register(*src) as usize] == Kind::Any {
                refine(state, register(*src), kind);
            }
            state.set(register(*dst), kind);
        }
        (way, _) => {
            if way != Way::Step && !matches!(instruction,
                I::Move { .. } | I::PushFromRegister { .. } | I::LogicalNot { .. }
                | I::JumpIfTrue { .. } | I::JumpIfFalse { .. } | I::LogicalAnd { .. } | I::LogicalOr { .. }
            ) {
                // Once checked, the registers it reads are known to hold numbers.
                let reads = effects(instruction).map_or(0, |(reads, _)| reads);
                for i in 0..state.kinds.len() as u32 {
                    if reads >> i & 1 == 1 && state.kinds[i as usize] == Kind::Any {
                        refine(state, i, if level == 0 { Kind::Int } else { Kind::Float });
                    }
                }
            }
            let writes = effects(instruction).map_or(0, |(_, writes)| writes);
            let kind = if let Way::Inline(kind) = way { kind } else { Kind::Any };
            for i in 0..state.kinds.len() as u32 {
                if writes >> i & 1 == 1 {
                    state.set(i, kind);
                }
            }
        }
    }
}

/// Notes that an unknown register was checked to hold a number.
pub(super) fn refine(state: &mut State, register: u32, kind: Kind) {
    state.kinds[register as usize] = kind;
    state.plain |= 1 << register;
    // An integer used as a float is stored as the integer it was, which is the same number.
    state.stored |= 1 << register;
}

impl Plan {
    /// Plans everything reachable from `entry`. `names` has the functions that variables hold, for
    /// code without an interpreter frame.
    pub(super) fn new(
        code: &CodeBlock,
        entry: u32,
        state: State,
        levels: &Levels,
        names: Option<&FxHashMap<u32, u64>>,
    ) -> Option<Self> {
        // Find the instructions and where blocks start.
        let mut instructions = BTreeMap::new();
        let mut starts = vec![entry];
        let mut work = vec![entry];
        while let Some(mut pc) = work.pop() {
            while !instructions.contains_key(&pc) {
                let (instruction, next) = code.bytecode.next_instruction(pc as usize);
                if let Some(target) = target(&instruction) {
                    starts.push(target);
                    work.push(target);
                    starts.push(next as u32);
                }
                let stop = ends(&instruction);
                instructions.insert(pc, (instruction, next as u32));
                if instructions.len() > 2000 {
                    return None;
                }
                if stop {
                    break;
                }
                pc = next as u32;
            }
        }
        starts.sort_unstable();
        starts.dedup();
        starts.retain(|start| instructions.contains_key(start));

        // Split them into blocks, with the blocks each leads to.
        let mut ranges = BTreeMap::new();
        for &start in &starts {
            let mut pc = start;
            let mut follows = Vec::new();
            loop {
                let (instruction, next) = &instructions[&pc];
                if let Some(target) = target(instruction) {
                    follows.push(target);
                }
                if ends(instruction) {
                    break;
                }
                if target(instruction).is_some() || starts.binary_search(next).is_ok() {
                    follows.push(*next);
                    break;
                }
                pc = *next;
            }
            ranges.insert(start, (pc, follows));
        }

        // Which registers are read later.
        let all = if state.kinds.len() >= 64 { u64::MAX } else { (1 << state.kinds.len()) - 1 };
        let mut live_in: FxHashMap<u32, u64> = FxHashMap::default();
        let mut live_after = FxHashMap::default();
        let mut receiver_moves = FxHashSet::default();
        loop {
            let mut changed = false;
            for (&start, (last, follows)) in ranges.iter().rev() {
                let mut live = follows
                    .iter()
                    .fold(0, |live, block| live | live_in.get(block).copied().unwrap_or(0));
                let mut receivers = 0_u64;
                for (&pc, (instruction, _)) in instructions.range(start..=*last).rev() {
                    let access = effects(instruction);
                    // This local hint needs only the first backwards pass. Stop at
                    // the defining write, even when a temporary is reused in the block.
                    if live_after.insert(pc, live).is_none() {
                        if let Instruction::Move { dst, .. } = instruction
                            && receivers & (1 << register(*dst)) != 0
                        {
                            receiver_moves.insert(pc);
                        }
                        receivers &= !access.map_or(all, |(_, writes)| writes);
                        if let Instruction::GetPropertyByValue { object, .. }
                            | Instruction::SetPropertyByValue { object, .. } = instruction
                        {
                            receivers |= 1 << register(*object);
                        }
                    }
                    live = match access {
                        Some((reads, writes)) => live & !writes | reads,
                        None => all,
                    };
                    // A handler may read anything.
                    if code.find_handler(pc).is_some() {
                        live = all;
                    }
                }
                changed |= live_in.insert(start, live) != Some(live);
            }
            if !changed {
                break;
            }
        }

        // What registers hold, until nothing changes.
        let mut blocks: BTreeMap<u32, Block> = BTreeMap::new();
        let mut work = vec![(entry, state)];
        while let Some((start, incoming)) = work.pop() {
            let live = live_in[&start];
            let (last, follows) = &ranges[&start];
            if let Some(block) = blocks.get_mut(&start) {
                if !block.state.join(&incoming, live) {
                    continue;
                }
            } else {
                let mut state = incoming;
                let same = state.clone();
                state.join(&same, live);
                blocks.insert(start, Block { end: *last, state, live });
            }
            let mut state = blocks[&start].state.clone();
            let mut left = false;
            for (&pc, (instruction, _)) in instructions.range(start..=*last) {
                let level = levels.get(&pc).copied().unwrap_or(0);
                if way(instruction, &state, level, names.is_none()) == Way::Leave {
                    left = true;
                    break;
                }
                after(instruction, pc, &mut state, levels, names);
            }
            if left {
                continue;
            }
            for &follow in follows {
                work.push((follow, state.clone()));
            }
        }
        Some(Self { blocks, live_after, receiver_moves })
    }
}
