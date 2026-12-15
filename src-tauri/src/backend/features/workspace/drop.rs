use std::collections::{HashMap, HashSet};

use super::{WorkspaceError, WorkspaceItemPlacement, WorkspacePoint, WorkspaceSnapshot, grid_capacity, grid_position};
use crate::contracts::HitRegion;

/// 拖到应用/程序图标上：目标是「用这个程序打开拖来的文件」，既不插入也不移动。
///
/// 桌面项目的命中区 id 就是绝对路径（`stable_reference`），所以判定只看扩展名，
/// 不在 OLE 回调里做 Shell 解析。命中区还必须对得上当前快照成员，避免拿旧区误开程序。
/// 来源不参与判定：从桌面内部拖到程序图标中央同样用该程序打开，与从资源管理器拖进来一致。
/// 命中范围只取图标**中央 50% 的方框**：左右各 25%、上下各 25% 留给插入热区，
/// 否则压在整个图标上都算「打开程序」，桌面上（快捷方式占多数）的左右插入会等于消失。
///
/// 插入热区是渲染端发布的插入槽（`fence-slot`，见 [`crate::backend::drop_bridge::fence_insertion`]）：
/// 槽内除这个中央方框以外的区域全部算插入，所以「插入 > 拖放打开」成立——只有在方框里才打开程序。
pub(crate) fn open_with_at(pointer: &WorkspacePoint, regions: &[HitRegion], snapshot: &WorkspaceSnapshot) -> Option<String>
{
    let region = regions.iter().filter(|region| pointer.left >= region.left && pointer.left < region.left + region.width && pointer.top >= region.top && pointer.top < region.top + region.height).max_by_key(|region| region.priority)?;
    if region.kind != "desktop-item"
    {
        return None;
    }
    if (pointer.left - region.left - region.width / 2.0).abs() > region.width * 0.25 || (pointer.top - region.top - region.height / 2.0).abs() > region.height * 0.25
    {
        return None; // 图标四周留给插入，只有压中心才是程序目标。
    }
    let program = is_program_path(&region.id)?;
    let known = snapshot.unclassified_items.iter().any(|item| item.stable_reference == region.id) || snapshot.fences.iter().any(|fence| fence.members.contains(&region.id));
    known.then_some(program)
}

/// 会双击启动进程的扩展名；其余（文档、快捷方式之外的普通文件）不算应用目标。
fn is_program_path(path: &str) -> Option<String>
{
    let extension = std::path::Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    matches!(extension.as_str(), "exe" | "com" | "bat" | "cmd" | "lnk" | "url").then(|| path.to_owned())
}

/// 释放时固定的共享目标和源视图空间意图，文件完成后不重新命中。
#[derive(Clone, Debug)]
pub(crate) struct DropTarget
{
    pub monitor_id: String,                        // 原空间目标显示器。
    pub revision: u64,                             // 开始传输前必须一致的布局版本。
    pub fence_id: Option<String>,                  // 全局稳定围栏身份；None 表示未归类。
    pub portal_id: Option<String>,                 // 文件夹门户实例身份；与围栏和未归类互斥。
    pub portal_path: Option<String>,               // 当前门户目录，供真实投放锁定目标。
    pub before_item_id: Option<String>,            // 手动顺序的稳定后继。
    pub position: WorkspacePoint,                  // 已扣除锚点偏移的释放位置。
    pub free: bool,                                // 内部 Alt 自由定位。
    pub insertion: Option<(String, String)>,       // 原生几何确认的桌面插入目标与方向。
    pub scrolls: Vec<super::WorkspaceFenceScroll>, // 原视图最终滚动位置。
}

/// 一次外部投放的布局部分，供同一 Shell 历史单元按成功项目恢复。
#[derive(Clone, Debug)]
pub(crate) struct DropLayoutChange
{
    pub before: WorkspaceSnapshot,    // 实际提交之前的状态，不回滚等待期间其他操作。
    pub after: WorkspaceSnapshot,     // 本次已持久化的状态。
    pub layout_only_ids: Vec<String>, // 没有执行文件传输的已有项目。
    pub item_ids: Vec<String>,        // 实际完成归属提交的准确结果身份。
}

impl super::WorkspaceState
{
    /// 按准确文件完成映射恢复共享归属，只恢复未被后续操作改变的位置。
    pub(crate) fn restore_drop_layout(&self, change: &DropLayoutChange, mappings: &[(String, String, String, bool)], files: &crate::contracts::DesktopItemSnapshot) -> Result<Vec<String>, WorkspaceError>
    {
        let mut current = self.snapshot.lock().map_err(|_| WorkspaceError::state_unavailable())?; // 当前工作区权威。
        let imported = self.explorer_layout_imported.lock().map_err(|_| WorkspaceError::state_unavailable())?; // 与布局共同保存的导入状态。
        let mut candidate = current.clone(); // 只恢复当前统一布局。
        let original_positions = candidate.unclassified_items.clone(); // 空间冲突时保留后续操作结果。
        let active = files.items.iter().map(|item| item.stable_reference.as_str()).collect::<HashSet<_>>(); // 只使用本次明确枚举的实际身份。
        let mut restored = Vec::new(); // 归属检查成功的原历史身份。
        let mut retired = HashSet::new(); // 文件已离开桌面的准确旧引用，不清扫其他新增文件。
        for (original, previous, actual, redo) in mappings
        {
            let (desired, expected) = if *redo { (&change.after, &change.before) } else { (&change.before, &change.after) };
            let expected_owner = expected.fences.iter().find(|fence| fence.members.contains(original)).map(|fence| fence.id.as_str());
            let desired_fence = desired.fences.iter().find(|fence| fence.members.contains(original));
            let current_owner = candidate.fences.iter().find(|fence| fence.members.contains(previous) || fence.members.contains(actual)).map(|fence| fence.id.clone());
            let file_change = previous != actual; // 布局项目的映射始终使用同一身份。
            if file_change && !active.contains(previous.as_str())
            {
                retired.insert(previous.clone());
            }
            if !active.contains(actual.as_str())
            {
                if file_change
                {
                    restored.push(original.clone());
                }
                continue; // 已移动到桌面外或回收站，只清理确切旧引用，不添加回收站成员。
            }
            if current_owner.as_deref() != expected_owner && !(file_change && current_owner.is_none())
            {
                continue;
            } // 其他操作已改归属时保留现状。
            if let Some(fence) = desired_fence
                && !candidate.fences.iter().any(|current| current.id == fence.id)
            {
                continue;
            } // 不复活已经删除的围栏。
            for fence in &mut candidate.fences
            {
                fence.members.retain(|id| id != actual && (id != previous || active.contains(previous.as_str())));
            }
            if let Some(fence) = desired_fence
            {
                let index = fence.members.iter().position(|id| id == original).unwrap_or(fence.members.len());
                let target = candidate.fence_mut(&fence.id)?;
                let successor = fence.members.iter().skip(index + 1).find_map(|id| target.members.iter().position(|current| current == id)).unwrap_or(target.members.len()); // 后继不存在时追加，保留其他并发成员。
                target.members.insert(successor, actual.clone());
                candidate.unclassified_items.retain(|item| &item.stable_reference != actual);
            }
            else if let Some(wanted) = desired.unclassified_items.iter().find(|item| &item.stable_reference == original)
                && (file_change || expected_owner.is_some())
            {
                let mut position = wanted.clone(); // 历史恢复明确保存的桌面位置。
                position.stable_reference.clone_from(actual);
                candidate.unclassified_items.retain(|item| &item.stable_reference != actual);
                candidate.unclassified_items.push(position);
            }
            if let Some(item) = candidate.unclassified_items.iter_mut().find(|item| &item.stable_reference == actual)
                && let Some(wanted) = desired.unclassified_items.iter().find(|item| &item.stable_reference == original)
                && let Some(applied) = expected.unclassified_items.iter().find(|item| &item.stable_reference == original)
                && (file_change || (item.position == applied.position && item.monitor_id == applied.monitor_id))
            {
                item.position = wanted.position;
                item.monitor_id.clone_from(&wanted.monitor_id);
                item.projection_position = None;
                item.projection_monitor_id = None;
            }
            restored.push(original.clone());
        }
        let clean = |snapshot: &mut WorkspaceSnapshot| {
            for fence in &mut snapshot.fences
            {
                fence.members.retain(|id| !retired.contains(id));
            }
            snapshot.unclassified_items.retain(|item| !retired.contains(&item.stable_reference));
            snapshot.normalize_interaction();
        }; // 只清理成功移出工作区的准确引用。
        clean(&mut candidate);
        if !restored.is_empty()
        {
            let redo = mappings.first().is_some_and(|mapping| mapping.3); // 一轮历史只恢复一个方向。
            let (desired, expected) = if redo { (&change.after, &change.before) } else { (&change.before, &change.after) };
            for item in &mut candidate.unclassified_items
            {
                if change.item_ids.contains(&item.stable_reference)
                {
                    continue;
                }
                if let Some(wanted) = desired.unclassified_items.iter().find(|old| old.stable_reference == item.stable_reference)
                    && let Some(applied) = expected.unclassified_items.iter().find(|old| old.stable_reference == item.stable_reference)
                    && item.position == applied.position
                    && item.monitor_id == applied.monitor_id
                {
                    item.position = wanted.position;
                    item.monitor_id.clone_from(&wanted.monitor_id);
                } // 只恢复这次插入实际挤开的项目，不覆盖后续独立移动。
            }
            loop
            {
                let conflicts = candidate.unclassified_items.iter().enumerate().filter(|(index, item)| candidate.unclassified_items.iter().enumerate().any(|(other, candidate)| other != *index && candidate.monitor_id == item.monitor_id && candidate.position == item.position)).filter_map(|(_, item)| original_positions.iter().find(|old| old.stable_reference == item.stable_reference && (old.position != item.position || old.monitor_id != item.monitor_id)).cloned()).collect::<Vec<_>>();
                if conflicts.is_empty()
                {
                    break;
                }
                for original in conflicts
                {
                    if let Some(item) = candidate.unclassified_items.iter_mut().find(|item| item.stable_reference == original.stable_reference)
                    {
                        item.position = original.position;
                        item.monitor_id = original.monitor_id;
                    }
                } // 部分文件未撤销时不能把其他项目恢复进仍被占用的位置。
            }
        }
        for (_, _, actual, _) in mappings.iter().filter(|(original, _, _, _)| restored.contains(original))
        {
            let Some(index) = candidate.unclassified_items.iter().position(|item| &item.stable_reference == actual)
            else
            {
                continue;
            }; // 只调整本次实际恢复的桌面项目。
            let item = &candidate.unclassified_items[index]; // 保存的位置可能已被后续独立操作使用。
            if candidate.unclassified_items.iter().any(|other| other.stable_reference != item.stable_reference && other.monitor_id == item.monitor_id && other.position == item.position)
            {
                let mut item = candidate.unclassified_items.remove(index); // 自身不参与空格计算。
                item.position = candidate.nearest_unclassified_position(&item.monitor_id, item.position)?;
                candidate.unclassified_items.insert(index, item);
            }
        }
        self.sort_fences(&mut candidate)?;
        candidate.revision = current.revision.max(candidate.revision).saturating_add(1);
        candidate.validate()?;
        let store = super::save_workspace_store(&self.persistence_path, &candidate, *imported).map_err(|error| WorkspaceError::persistence_failed(&error))?; // 原子保存后才发布状态。
        *current = candidate;
        self.schedule_auto_snapshot(store);
        Ok(restored)
    }

    /// 在磁盘传输前模拟完整成功集合，容量不足不启动文件操作。
    pub(crate) fn preflight_drop(&self, target: &DropTarget, existing: &[String], new_count: usize) -> Result<(), WorkspaceError>
    {
        let current = self.snapshot.lock().map_err(|_| WorkspaceError::state_unavailable())?;
        if current.revision != target.revision
        {
            return Err(WorkspaceError::invalid_command("投放视图已经失效"));
        }
        let mut candidate = current.clone(); // 仅模拟，不写入占位数据。
        let mut ids = existing.to_vec(); // 成功时要一起提交的完整集合。
        let monitor_id = target.fence_id.as_deref().map(|id| candidate.fence(id).map(|fence| fence.monitor_id.clone())).transpose()?.unwrap_or_else(|| target.monitor_id.clone()); // 围栏来源位置使用围栏持久显示器。
        let grid = candidate.monitor_grids.iter().find(|entry| entry.monitor_id == monitor_id).or_else(|| candidate.monitor_grids.iter().find(|entry| entry.monitor_id == target.monitor_id)).map(|entry| entry.grid).ok_or_else(|| WorkspaceError::invalid_command("投放显示器不存在"))?;
        let mut occupied = candidate.unclassified_items.iter().filter(|item| item.monitor_id == monitor_id).map(|item| (item.position.left.to_bits(), item.position.top.to_bits())).collect::<HashSet<_>>();
        for index in 0..new_count
        {
            let id = format!("__drop-reservation-{}-{index}", target.revision); // 只存在于此函数的模拟身份。
            if candidate.unclassified_items.iter().any(|item| item.stable_reference == id)
            {
                return Err(WorkspaceError::invalid_command("投放模拟身份冲突"));
            }
            let position = if target.fence_id.is_some()
            {
                grid_position(grid, 0)
            }
            else
            {
                (0..grid_capacity(grid)?).map(|slot| grid_position(grid, slot)).find(|point| occupied.insert((point.left.to_bits(), point.top.to_bits()))).ok_or_else(|| WorkspaceError::invalid_command("投放目标空间不足"))?
            }; // 围栏投放不预留桌面容量。
            candidate.unclassified_items.push(super::UnclassifiedItemSnapshot { stable_reference: id.clone(), monitor_id: monitor_id.clone(), projection_monitor_id: None, projection_position: None, position, z_index: 0 });
            ids.push(id);
        }
        candidate.apply_drop(target, &ids)?;
        Ok(())
    }

    /// 文件事实协调后一次保存准确归属，由 Shell 联合历史记录本次操作。
    pub(crate) fn commit_external_drop(&self, target: &DropTarget, item_ids: &[String], layout_only_ids: &[String], files: &crate::contracts::DesktopItemSnapshot) -> Result<(WorkspaceSnapshot, DropLayoutChange), WorkspaceError>
    {
        if item_ids.iter().any(|id| !files.items.iter().any(|item| &item.stable_reference == id))
        {
            return Err(WorkspaceError::invalid_command("投放结果未出现在 Shell 项目集合"));
        }
        let mut current = self.snapshot.lock().map_err(|_| WorkspaceError::state_unavailable())?; // 文件传输期间的后续操作必须保留。
        let imported = self.explorer_layout_imported.lock().map_err(|_| WorkspaceError::state_unavailable())?; // 共同保存的导入状态。
        let mut history = self.history.lock().map_err(|_| WorkspaceError::state_unavailable())?; // 与环境协调采用相同锁顺序。
        let mut names = self.item_names.lock().map_err(|_| WorkspaceError::state_unavailable())?; // 文件事实与排序名称在保存成功后共同提交。
        let next_names = files.items.iter().map(|item| (item.stable_reference.clone(), item.display_name.to_lowercase())).collect(); // 本次完整 Shell 名称观察。
        let before = current.clone(); // 实际提交前状态，用于部分补偿。
        let mut candidate = before.clone(); // 保存前不改变内存。
        // 围栏投放与空白桌面投放都要先落临时记录：`apply_drop` 要按目标位置算放置，
        // 只有门户在 `complete_external` 里提前返回、不会走到这里。缺了这段，
        // 资源管理器拖到空白桌面会在算位置时被当成“拖动项目不存在”而放弃布局。
        if target.portal_id.is_none()
        {
            for id in item_ids
            {
                if candidate.contains_item(id)
                {
                    continue;
                }
                candidate.unclassified_items.push(super::UnclassifiedItemSnapshot { stable_reference: id.clone(), monitor_id: target.monitor_id.clone(), projection_monitor_id: None, projection_position: None, position: target.position, z_index: 0 });
            } // 调用方已按 Shell 成功结果校验身份；围栏提交前的临时记录不占桌面容量、不持久化。
        }
        candidate.apply_drop(target, item_ids)?;
        Self::sort_fences_with_names(&mut candidate, &next_names);
        candidate.revision = current.revision.saturating_add(1);
        candidate.validate()?;
        let store = super::save_workspace_store(&self.persistence_path, &candidate, *imported).map_err(|error| WorkspaceError::persistence_failed(&error))?; // 持久化后再提交联合历史结果。
        history.redo.clear();
        *current = candidate.clone();
        *names = next_names;
        self.schedule_auto_snapshot(store);
        Ok((candidate.clone(), DropLayoutChange { before, after: candidate, layout_only_ids: layout_only_ids.to_vec(), item_ids: item_ids.to_vec() }))
    }
}

impl WorkspaceSnapshot
{
    /// 对单份空间投影应用投放意图，预检与实际提交使用同一规则。
    fn apply_drop(&mut self, target: &DropTarget, ids: &[String]) -> Result<(), WorkspaceError>
    {
        if ids.is_empty()
        {
            return Err(WorkspaceError::invalid_command("投放集合为空"));
        }
        let placements = if target.fence_id.is_some()
        {
            Vec::new()
        }
        else
        {
            self.grid_drop_placements_at(ids, &target.monitor_id, target.position, target.free, target.insertion.as_ref(), None)?
        };
        self.apply(super::WorkspaceCommand::CommitItemDrag { anchor_item_id: ids[0].clone(), item_ids: ids.to_vec(), placements, target_fence_id: target.fence_id.clone(), before_item_id: target.before_item_id.clone(), fence_scrolls: target.scrolls.clone() }, Some(&target.monitor_id))?;
        self.validate()
    }

    /// 沿用前端 resolveGridDrop 的最近槽位与组内几何规则，原生释放不等待页面答复。
    #[cfg(test)]
    pub(crate) fn grid_drop_placements(&self, item_ids: &[String], monitor_id: &str, desired: WorkspacePoint, free: bool) -> Result<Vec<WorkspaceItemPlacement>, WorkspaceError> { self.grid_drop_placements_at(item_ids, monitor_id, desired, free, None, None) }

    /// 组吸附与四向传播共用来源槽位，所有被挤开的项目在同一领域事务提交。
    pub(crate) fn grid_drop_placements_at(&self, item_ids: &[String], monitor_id: &str, desired: WorkspacePoint, free: bool, insertion: Option<&(String, String)>, source_positions: Option<&[WorkspacePoint]>) -> Result<Vec<WorkspaceItemPlacement>, WorkspaceError>
    {
        super::validate_point(desired)?;
        if item_ids.is_empty() || item_ids.iter().collect::<HashSet<_>>().len() != item_ids.len()
        {
            return Err(WorkspaceError::invalid_command("拖动项目集合无效"));
        }
        let members = self.fences.iter().flat_map(|fence| fence.members.iter()).collect::<HashSet<_>>(); // 桌面落位仅使用未归类项目，围栏身份不占槽位。
        let positions = self.unclassified_items.iter().filter(|item| item_ids.contains(&item.stable_reference) || (!members.contains(&item.stable_reference) && item.projection_monitor_id.as_deref().unwrap_or(&item.monitor_id) == monitor_id)).map(|item| (&item.stable_reference, item.projection_position.unwrap_or(item.position))).collect::<Vec<_>>(); // 与前端目标屏投影相同的稳定输入顺序。
        let sources = item_ids.iter().enumerate().map(|(index, id)| positions.iter().find(|(candidate, _)| *candidate == id).map(|(_, point)| *point).or_else(|| self.contains_item(id).then(|| grid_position(self.grid, index as u32))).ok_or_else(|| WorkspaceError::invalid_command("拖动项目不存在"))).collect::<Result<Vec<_>, _>>()?; // 已有成员采用本次渲染来源，外部投放缺少几何时按当前顺序排列。
        let sources = if let Some(rendered) = source_positions
        {
            if rendered.len() != item_ids.len()
            {
                return Err(WorkspaceError::invalid_command("拖动来源几何不完整"));
            }
            for point in rendered
            {
                if !point.left.is_finite() || !point.top.is_finite()
                {
                    return Err(WorkspaceError::invalid_command("拖动来源几何无效"));
                }
            }
            rendered.to_vec()
        }
        else
        {
            sources
        }; // 内部来源优先使用拖动开始时的真实排列，外部投放保留领域规则。
        if free
        {
            let left = sources.iter().map(|position| position.left - sources[0].left).fold(0.0, f64::min); // 组内最左偏移。
            let top = sources.iter().map(|position| position.top - sources[0].top).fold(0.0, f64::min); // 组内最上偏移。
            return Ok(item_ids.iter().zip(sources.iter()).map(|(id, position)| WorkspaceItemPlacement { item_id: id.clone(), position: WorkspacePoint { left: desired.left.max(-left) + position.left - sources[0].left, top: desired.top.max(-top) + position.top - sources[0].top } }).collect());
        }
        let grid = self.monitor_grids.iter().find(|entry| entry.monitor_id == monitor_id).map(|entry| entry.grid).unwrap_or(self.grid); // 当前目标显示器的有效网格。
        let capacity = grid_capacity(grid)?; // 复用领域网格上限校验。
        // 按工作区列优先顺序为离网项目分配最近的未占槽位。
        let assign = |exclude_dragged: bool| {
            let mut used = HashSet::new(); // 已分配的列优先网格槽位。
            let mut slots = HashMap::new(); // 项目对应的稳定槽位。
            for (id, position) in &positions
            {
                if exclude_dragged && item_ids.contains(id)
                {
                    continue;
                }
                let nearest = (0..capacity).filter(|index| !used.contains(index)).min_by(|left, right| {
                    let left = grid_position(grid, *left); // 左候选的 DIP。
                    let right = grid_position(grid, *right); // 右候选的 DIP。
                    ((left.left - position.left).powi(2) + (left.top - position.top).powi(2)).total_cmp(&((right.left - position.left).powi(2) + (right.top - position.top).powi(2)))
                }); // 等距离时沿用较小槽位。
                if let Some(index) = nearest
                {
                    used.insert(index);
                    slots.insert(*id, index);
                }
            }
            slots
        };
        let occupied = assign(true).into_values().collect::<HashSet<_>>(); // 移除拖动集合后的占用。
        if capacity as usize - occupied.len() < item_ids.len()
        {
            return Err(WorkspaceError::invalid_command("目标区域空间不足"));
        }
        let assigned = assign(false); // 来源组的规范网格几何。
        if let Some((target, direction)) = insertion
            && !item_ids.contains(target)
        {
            let vertical = matches!(direction.as_str(), "up" | "down"); // 上下插入沿列传播，左右插入沿行传播。
            let before = matches!(direction.as_str(), "left" | "up");
            if !matches!(direction.as_str(), "left" | "right" | "up" | "down")
            {
                return Err(WorkspaceError::invalid_command("桌面插入方向无效"));
            }
            let others = assign(true);
            if let Some(target_slot) = others.get(target)
            {
                let index = *target_slot as usize + usize::from(!before);
                let mut slots = vec![None; capacity as usize]; // 移除拖动组后的有界占用。
                for (id, slot) in others
                {
                    slots[slot as usize] = Some(id);
                }
                let gap = if before { index.checked_sub(item_ids.len()) } else { Some(index) };
                let open_gap = gap.filter(|start| start + item_ids.len() <= slots.len() && (0..item_ids.len()).all(|offset| slots[start + offset].is_none()) && item_ids.iter().all(|id| assigned.get(id).is_none_or(|slot| (*slot as usize) < *start || *slot as usize >= start + item_ids.len())));
                if let Some(start) = open_gap
                {
                    for (offset, id) in item_ids.iter().enumerate()
                    {
                        slots[start + offset] = Some(id);
                    }
                    return Ok(item_ids
                        .iter()
                        .enumerate()
                        .map(|(offset, id)| {
                            let slot = (start + offset) as u32;
                            WorkspaceItemPlacement {
                                item_id: id.clone(),
                                position: if vertical
                                {
                                    grid_position(grid, slot)
                                }
                                else
                                {
                                    WorkspacePoint { left: grid.left + f64::from(slot % grid.columns) * grid.column_width, top: grid.top + f64::from(slot / grid.columns) * grid.row_height }
                                },
                            }
                        })
                        .collect());
                }
                let mut pending = std::collections::VecDeque::from(item_ids.iter().collect::<Vec<_>>()); // 插入组及被占项目依次传播。
                for slot in slots.iter_mut().skip(index)
                {
                    let Some(id) = pending.pop_front()
                    else
                    {
                        break;
                    };
                    if let Some(displaced) = slot.replace(id)
                    {
                        pending.push_back(displaced);
                    }
                }
                if !pending.is_empty()
                {
                    return Err(WorkspaceError::invalid_command("插入方向剩余空间不足"));
                }
                return Ok(slots
                    .into_iter()
                    .enumerate()
                    .filter_map(|(index, id)| {
                        id.map(|id| {
                            let slot = index as u32;
                            WorkspaceItemPlacement {
                                item_id: id.clone(),
                                position: if vertical
                                {
                                    grid_position(grid, slot)
                                }
                                else
                                {
                                    WorkspacePoint { left: grid.left + f64::from(slot % grid.columns) * grid.column_width, top: grid.top + f64::from(slot / grid.columns) * grid.row_height }
                                },
                            }
                        })
                    })
                    .collect());
            } // 等待文件时目标被移走，按当前空位落位，不猜测新插入身份。
        }
        let source_slot = |index: usize| assigned.get(&item_ids[index]).map(|slot| ((slot / grid.rows) as i64, (slot % grid.rows) as i64)).unwrap_or((((sources[index].left - grid.left) / grid.column_width).round() as i64, ((sources[index].top - grid.top) / grid.row_height).round() as i64)); // 源超出目标容量时保留其相对网格偏移。
        let anchor = source_slot(0); // 第一个项目是拖动锚点。
        let offsets = (0..item_ids.len())
            .map(|index| {
                if source_positions.is_some()
                {
                    return (((sources[index].left - sources[0].left) / grid.column_width).round() as i64, ((sources[index].top - sources[0].top) / grid.row_height).round() as i64);
                }
                let slot = source_slot(index); // 没有渲染来源时沿用规范网格。
                (slot.0 - anchor.0, slot.1 - anchor.1)
            })
            .collect::<Vec<_>>(); // 组内相对行列。
        let mut candidates = (0..capacity).collect::<Vec<_>>(); // 最近释放点优先，距离相同保持列优先顺序。
        candidates.sort_by(|left, right| {
            let first = grid_position(grid, *left); // 首个候选。
            let second = grid_position(grid, *right); // 第二个候选。
            ((first.left - desired.left).powi(2) + (first.top - desired.top).powi(2)).total_cmp(&((second.left - desired.left).powi(2) + (second.top - desired.top).powi(2))).then(left.cmp(right))
        });
        for candidate in &candidates
        {
            let slots = offsets
                .iter()
                .map(|(column, row)| {
                    let column = i64::from(candidate / grid.rows) + column; // 候选目标列。
                    let row = i64::from(candidate % grid.rows) + row; // 候选目标行。
                    (column >= 0 && column < i64::from(grid.columns) && row >= 0 && row < i64::from(grid.rows)).then_some((column * i64::from(grid.rows) + row) as u32)
                })
                .collect::<Option<Vec<_>>>(); // 任意成员越界则尝试下一个完整组锚点。
            if let Some(slots) = slots.filter(|slots| slots.iter().collect::<HashSet<_>>().len() == slots.len() && slots.iter().all(|slot| !occupied.contains(slot)))
            {
                return Ok(item_ids.iter().zip(slots).map(|(id, slot)| WorkspaceItemPlacement { item_id: id.clone(), position: grid_position(grid, slot) }).collect());
            }
        }
        let slots = (0..capacity).map(|offset| (candidates[0] + offset) % capacity).filter(|slot| !occupied.contains(slot)).take(item_ids.len()); // 组形状无法保留时从首选槽位循环填充空槽。
        Ok(item_ids.iter().zip(slots).map(|(id, slot)| WorkspaceItemPlacement { item_id: id.clone(), position: grid_position(grid, slot) }).collect())
    }
}

#[cfg(test)]
#[path = "drop.test.rs"]
mod tests;
