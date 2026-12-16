//! Provides an solver implementation based on the [`rattler_libsolv_c`] crate.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ffi::CString,
    mem::ManuallyDrop,
};

pub use input::cache_repodata;
use input::{add_repodata_records, add_solv_file, add_virtual_packages, parse_condition};
pub use libc_byte_slice::LibcByteSlice;
use output::{SolverOutput, get_required_packages};
use rattler_conda_types::{
    MatchSpec, MatchSpecCondition, NamelessMatchSpec, RepoDataRecord, SolverResult,
    match_spec::package_name_matcher::PackageNameMatcher,
};
use wrapper::{
    flags::SolverFlag,
    pool::{MatchSpecId, Pool, Verbosity},
    repo::Repo,
    solve_goal::SolveGoal,
};

use crate::{
    ChannelPriority, IntoRepoData, SolveError, SolveStrategy, SolverRepoData, SolverTask,
    priority_tier::PriorityTier,
};

mod input;
mod libc_byte_slice;
mod output;
mod wrapper;

/// Represents the information required to load available packages into libsolv
/// for a single channel and platform combination
#[derive(Clone)]
pub struct RepoData<'a> {
    /// The actual records after parsing `repodata.json`
    pub records: Vec<&'a RepoDataRecord>,

    /// The in-memory .solv file built from the records (if available)
    pub solv_file: Option<&'a LibcByteSlice>,

    /// The multichannel the channel of these records belongs to, see
    /// [`crate::ChannelRepoData`].
    pub multi_channel: Option<&'a str>,
}

impl<'a> FromIterator<&'a RepoDataRecord> for RepoData<'a> {
    fn from_iter<T: IntoIterator<Item = &'a RepoDataRecord>>(iter: T) -> Self {
        Self {
            records: Vec::from_iter(iter),
            solv_file: None,
            multi_channel: None,
        }
    }
}

impl<'a> RepoData<'a> {
    /// Constructs a new `LibsolvRsRepoData`
    #[deprecated(since = "0.6.0", note = "use From::from instead")]
    pub fn from_records(records: impl Into<Vec<&'a RepoDataRecord>>) -> Self {
        Self {
            records: records.into(),
            solv_file: None,
            multi_channel: None,
        }
    }

    /// Returns the channel priority tier of these records.
    fn priority_tier(&self) -> Option<PriorityTier<'a>> {
        let first = self.records.first()?;
        Some(PriorityTier::new(
            self.multi_channel,
            first.channel.as_deref(),
        ))
    }
}

impl<'a> SolverRepoData<'a> for RepoData<'a> {
    fn set_multi_channel(&mut self, name: &'a str) {
        self.multi_channel = Some(name);
    }
}

/// Convenience method that converts a string reference to a `CString`,
/// replacing NUL characters with whitespace (`b' '`)
fn c_string<T: AsRef<str>>(str: T) -> CString {
    let bytes = str.as_ref().as_bytes();

    let mut vec = Vec::with_capacity(bytes.len() + 1);
    vec.extend_from_slice(bytes);

    for byte in &mut vec {
        if *byte == 0 {
            *byte = b' ';
        }
    }

    // Trailing 0
    vec.push(0);

    // Safe because the string does is guaranteed to have no NUL bytes other than
    // the trailing one
    unsafe { CString::from_vec_with_nul_unchecked(vec) }
}

fn unsupported_matchspec_flags() -> SolveError {
    SolveError::UnsupportedOperations(vec!["matchspec flags".to_string()])
}

fn match_spec_condition_has_flags(condition: &MatchSpecCondition) -> bool {
    match condition {
        MatchSpecCondition::MatchSpec(match_spec) => match_spec_has_flags(match_spec),
        MatchSpecCondition::And(left, right) | MatchSpecCondition::Or(left, right) => {
            match_spec_condition_has_flags(left) || match_spec_condition_has_flags(right)
        }
    }
}

fn match_spec_has_flags(match_spec: &MatchSpec) -> bool {
    match_spec.flags.is_some()
        || match_spec
            .condition
            .as_ref()
            .is_some_and(match_spec_condition_has_flags)
}

fn ensure_matchspec_flags_supported(match_spec: &MatchSpec) -> Result<(), SolveError> {
    if match_spec_has_flags(match_spec) {
        Err(unsupported_matchspec_flags())
    } else {
        Ok(())
    }
}

/// A [`Solver`] implemented using the `libsolv` library
#[derive(Default)]
pub struct Solver;

impl super::SolverImpl for Solver {
    type RepoData<'a> = RepoData<'a>;

    fn solve<
        'a,
        R: IntoRepoData<'a, Self::RepoData<'a>>,
        TAvailablePackagesIterator: IntoIterator<Item = R>,
    >(
        &mut self,
        task: SolverTask<'a, TAvailablePackagesIterator>,
    ) -> Result<SolverResult, SolveError> {
        if task.timeout.is_some() {
            return Err(SolveError::UnsupportedOperations(vec![
                "timeout".to_string(),
            ]));
        }

        if task.strategy != SolveStrategy::Highest {
            return Err(SolveError::UnsupportedOperations(vec![
                "strategy".to_string(),
            ]));
        }

        if !task.excluded_candidates.is_empty() {
            return Err(SolveError::UnsupportedOperations(vec![
                "excluded_candidates".to_string(),
            ]));
        }

        // libsolv's candidate policy always consults the repo priority before
        // the version, so the version-first ordering (version, then channel,
        // then build number) cannot be expressed through repo priorities.
        if task.channel_priority == ChannelPriority::VersionFirst {
            return Err(SolveError::UnsupportedOperations(vec![
                "version-first channel priority".to_string(),
            ]));
        }

        if !task.flag_preferences.is_empty() {
            return Err(SolveError::UnsupportedOperations(vec![
                "flag_preferences".to_string(),
            ]));
        }

        for spec in task.specs.iter().chain(task.constraints.iter()) {
            ensure_matchspec_flags_supported(spec)?;
        }

        // Construct a default libsolv pool
        let pool = Pool::default();

        // Setup proper logging for the pool
        pool.set_debug_callback(|msg, _flags| {
            tracing::event!(tracing::Level::DEBUG, "{}", msg.trim_end());
        });
        pool.set_debug_level(Verbosity::Low);

        let repodatas: Vec<Self::RepoData<'_>> = task
            .available_packages
            .into_iter()
            .map(IntoRepoData::into)
            .collect();

        // Determine the channel priority for each priority tier in the repodata in the
        // order in which the repodatas are passed, where the first tier will have
        // the highest priority value and each successive tier will descend
        // in priority value. A tier is either a single channel or all channels of
        // a multichannel, which therefore share one priority. If not strict, the
        // highest priority value will be 0 and the channel priority map will not
        // be populated as it will not be used.
        // Both `Strict` and `Flexible` channel priority assign descending
        // priorities to the tiers in order. The difference is only in the
        // `SOLVER_FLAG_STRICT_REPO_PRIORITY` flag set below: with it enabled
        // the solver never crosses tier boundaries, while with it
        // disabled the solver prefers higher-priority tiers but
        // falls back to lower-priority ones when required to find a solution.
        let use_channel_priority = matches!(
            task.channel_priority,
            ChannelPriority::Strict | ChannelPriority::Flexible
        );
        let mut highest_priority: i32 = 0;
        let tier_priority = if use_channel_priority {
            let mut seen_tiers = HashSet::new();
            let mut tier_order = Vec::new();
            for tier in repodatas.iter().filter_map(RepoData::priority_tier) {
                if seen_tiers.insert(tier) {
                    tier_order.push(tier);
                }
            }
            let mut tier_priority = HashMap::new();
            for (index, tier) in tier_order.iter().enumerate() {
                let reverse_index = tier_order.len() - index;
                if index == 0 {
                    highest_priority = reverse_index as i32;
                }
                tier_priority.insert(*tier, reverse_index as i32);
            }
            tier_priority
        } else {
            HashMap::new()
        };

        // Add virtual packages
        let repo = Repo::new(&pool, "virtual_packages", highest_priority);
        add_virtual_packages(&pool, &repo, &task.virtual_packages);

        // Mark the virtual packages as installed.
        pool.set_installed(&repo);

        // Create repos for all channel + platform combinations
        let mut repo_mapping = HashMap::new();
        let mut all_repodata_records = Vec::new();
        for repodata in repodatas.iter() {
            let Some(tier) = repodata.priority_tier() else {
                continue;
            };
            let channel_name = &repodata.records[0].channel;

            // We dont want to drop the Repo, its stored in the pool anyway.
            let priority: i32 = if use_channel_priority {
                *tier_priority.get(&tier).unwrap()
            } else {
                0
            };
            let repo = ManuallyDrop::new(Repo::new(
                &pool,
                channel_name.as_ref().map_or("<direct>", String::as_str),
                priority,
            ));

            if let Some(solv_file) = repodata.solv_file {
                add_solv_file(&pool, &repo, solv_file);
            } else {
                add_repodata_records(
                    &pool,
                    &repo,
                    repodata.records.iter().copied(),
                    task.exclude_newer.as_ref(),
                )?;
            }

            // Keep our own info about repodata_records
            repo_mapping.insert(repo.id(), repo_mapping.len());
            all_repodata_records.push(repodata.records.clone());
        }

        // Create a special pool for records that are already installed or locked.
        //
        // These records are favored, so a record newer than the cutoff is left
        // out here as well. Otherwise the solver would prefer it over its
        // excluded copy from the repodata.
        let repo = Repo::new(&pool, "locked", highest_priority);
        let installed_solvables = add_repodata_records(
            &pool,
            &repo,
            task.locked_packages.iter().copied(),
            task.exclude_newer.as_ref(),
        )?;

        // Also add the installed records to the repodata
        repo_mapping.insert(repo.id(), repo_mapping.len());
        all_repodata_records.push(task.locked_packages.clone());

        // Create a special pool for records that are pinned and cannot be changed.
        let repo = Repo::new(&pool, "pinned", highest_priority);
        let pinned_solvables =
            add_repodata_records(&pool, &repo, task.pinned_packages.iter().copied(), None)?;

        // Also add the installed records to the repodata
        repo_mapping.insert(repo.id(), repo_mapping.len());
        all_repodata_records.push(task.pinned_packages.clone());

        // Create a special pool for additional records. These are plain
        // candidates: unlike the locked and pinned records they are neither
        // favored nor locked.
        //
        // Channel priority must not discard an additional record, but an
        // additional record must not make strict channel priority discard a
        // channel record either. Give each record the priority of the
        // highest-priority channel that already contains its package name; if
        // no channel contains it, fall back to the highest priority.
        let mut additional_repos = Vec::new();
        if !task.additional_packages.is_empty() {
            let mut package_priority = HashMap::new();

            for repodata in &repodatas {
                let Some(tier) = repodata.priority_tier() else {
                    continue;
                };
                let priority = if use_channel_priority {
                    *tier_priority.get(&tier).unwrap()
                } else {
                    0
                };

                for record in repodata.records.iter().copied() {
                    package_priority
                        .entry(record.package_record.name.as_normalized())
                        .and_modify(|existing: &mut i32| *existing = (*existing).max(priority))
                        .or_insert(priority);
                }
            }

            let mut by_priority: BTreeMap<i32, Vec<&RepoDataRecord>> = BTreeMap::new();
            for record in task.additional_packages.iter().copied() {
                let priority = package_priority
                    .get(record.package_record.name.as_normalized())
                    .copied()
                    .unwrap_or(highest_priority);
                by_priority.entry(priority).or_default().push(record);
            }

            // Create the highest-priority groups first and keep the repos alive
            // until the solve has completed.
            for (priority, records) in by_priority.into_iter().rev() {
                let repo = Repo::new(&pool, format!("additional-{priority}"), priority);
                add_repodata_records(
                    &pool,
                    &repo,
                    records.iter().copied(),
                    task.exclude_newer.as_ref(),
                )?;

                repo_mapping.insert(repo.id(), repo_mapping.len());
                all_repodata_records.push(records);
                additional_repos.push(repo);
            }
        }

        // Create data-structures for solving
        pool.create_whatprovides();

        // Add matchspec to the queue
        let mut goal = SolveGoal::default();

        // Favor the currently installed packages
        for favor_solvable in installed_solvables {
            goal.favor(favor_solvable);
        }

        // Lock the currently pinned packages
        for locked_solvable in pinned_solvables {
            goal.lock(locked_solvable);
        }

        // Specify the matchspec requests
        for spec in task.specs {
            // Strip extras and condition from the spec before passing to libsolv
            // (libsolv doesn't understand extras or conditional syntax directly)
            let (base_spec, extras_opt, condition_opt) = {
                let mut base = spec.clone();
                let extras = base.extras.take();
                let condition = base.condition.take();
                (base, extras, condition)
            };

            // Create the base matchspec ID
            let base_id = pool.intern_matchspec(&base_spec);

            // If there's a condition, wrap the dependency with rel_cond
            let id = if let Some(condition) = condition_opt.as_ref() {
                let condition_id = parse_condition(condition, &pool);
                MatchSpecId(pool.rel_cond(base_id.into(), condition_id))
            } else {
                base_id
            };

            goal.install(id, false);

            // If the spec includes extras, also add dependencies on the synthetic extra solvables
            if let Some(extras) = extras_opt {
                // Only exact package names support extras
                if let Some(exact_name) = spec.name.as_exact() {
                    for extra in extras.iter() {
                        // Create a dependency on the synthetic "package[extra]" solvable
                        // We can't use MatchSpec::from_str or conda_matchspec because brackets
                        // have special meaning in conda matchspecs. Instead, we intern the name
                        // directly and use it as an Id
                        let extra_name = format!("{}[{}]", exact_name.as_normalized(), extra);
                        let name_id = pool.intern_str(extra_name.as_str());
                        // Convert StringId to MatchSpecId - this works because libsolv can use
                        // a simple name as a dependency specification
                        let extra_id = MatchSpecId(name_id.into());
                        goal.install(extra_id, false);
                    }
                }
            }
        }

        for spec in task.constraints {
            let id = pool.intern_matchspec(&spec);
            goal.install(id, true);
        }

        // Add virtual packages to the queue. We want to install these as part of the
        // solution as well. This ensures that if a package only has a constraint on a
        // virtual package, the virtual package is installed.
        for virtual_package in task.virtual_packages {
            let id = pool.intern_matchspec(&MatchSpec::from_nameless(
                NamelessMatchSpec::default(),
                PackageNameMatcher::Exact(virtual_package.name),
            ));
            goal.install(id, false);
        }

        // Construct a solver and solve the problems in the queue
        let mut solver = pool.create_solver();
        solver.set_flag(SolverFlag::allow_uninstall(), true);
        solver.set_flag(SolverFlag::allow_downgrade(), true);
        solver.set_flag(
            SolverFlag::strict_channel_priority(),
            task.channel_priority == ChannelPriority::Strict,
        );

        let transaction = solver
            .solve(&mut goal)
            .map_err(|messages| SolveError::Unsolvable(messages.into()))?;

        let SolverOutput {
            packages: required_records,
            extras,
        } = get_required_packages(
            &pool,
            &repo_mapping,
            &transaction,
            all_repodata_records.as_slice(),
        )
        .map_err(|unsupported_operation_ids| {
            SolveError::UnsupportedOperations(
                unsupported_operation_ids
                    .into_iter()
                    .map(|id| format!("libsolv operation {id}"))
                    .collect(),
            )
        })?;

        Ok(SolverResult {
            records: required_records,
            extras,
        })
    }
}

#[cfg(test)]
mod test {
    use rstest::rstest;

    use super::*;

    #[rstest]
    #[case("", "")]
    #[case("a\0b\0c\0d\0", "a b c d ")]
    #[case("a b c d", "a b c d")]
    #[case("😒", "😒")]
    fn test_c_string(#[case] input: &str, #[case] expected_output: &str) {
        let output = c_string(input);
        assert_eq!(output.as_bytes(), expected_output.as_bytes());
    }
}
