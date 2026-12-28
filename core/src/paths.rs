use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, collections::HashMap};
use url::Url;

#[derive(Debug, Clone, Serialize)]
pub struct PathNode {
    pub path: String,
    pub depth: usize,
    pub count: usize,
    pub parent: String,
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct LevelSummary {
    pub parent: String,
    pub total: usize,
    pub shown: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathSummary {
    pub nodes: Vec<PathNode>,
    pub paths: Vec<PathNode>,
    pub level_summaries: Vec<LevelSummary>,
}

#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PathSummaryOptions {
    pub max_per_level: i64,
    pub min_count: i64,
}

impl Default for PathSummaryOptions {
    fn default() -> Self {
        Self {
            max_per_level: 20,
            min_count: 2,
        }
    }
}

pub fn summarize(
    urls: &[String],
    opts: &PathSummaryOptions,
    compare: impl Fn(&str, &str) -> Ordering,
) -> PathSummary {
    let mut counts = HashMap::new();
    for input in urls {
        let Ok(url) = Url::parse(input) else {
            continue;
        };
        let mut path = String::new();
        for segment in url.path().split('/').filter(|s| !s.is_empty()) {
            path.push('/');
            path.push_str(segment);
            *counts.entry(path.clone()).or_insert(0_usize) += 1;
        }
    }
    let mut nodes: Vec<_> = counts
        .into_iter()
        .filter(|(_, count)| *count as i64 >= opts.min_count)
        .map(|(path, count)| {
            let (parent, name) = path
                .rsplit_once('/')
                .expect("each path starts with a slash");
            PathNode {
                depth: path.bytes().filter(|&ch| ch == b'/').count(),
                count,
                parent: if parent.is_empty() {
                    "/".into()
                } else {
                    parent.into()
                },
                name: name.into(),
                path,
            }
        })
        .collect();
    nodes.sort_by(|a, b| {
        a.depth
            .cmp(&b.depth)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| compare(&a.path, &b.path))
    });
    // Keep parent groups in first-seen order after the reference depth/count sort.
    let mut by_parent = HashMap::<&str, usize>::new();
    let mut groups = Vec::<Vec<&PathNode>>::new();
    for node in &nodes {
        let slot = by_parent.entry(&node.parent).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[*slot].push(node);
    }
    let mut paths = Vec::new();
    let mut level_summaries = Vec::new();
    for group in groups {
        let parent = &group[0].parent;
        let total = group.len();
        let shown = if parent == "/" {
            total
        } else if opts.max_per_level < 0 {
            total.saturating_sub(opts.max_per_level.unsigned_abs() as usize)
        } else {
            total.min(opts.max_per_level as usize)
        };
        if parent != "/" && total as i64 > opts.max_per_level {
            level_summaries.push(LevelSummary {
                parent: parent.clone(),
                total,
                shown,
            });
        }
        paths.extend(group.into_iter().take(shown).cloned());
    }
    PathSummary {
        nodes,
        paths,
        level_summaries,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_all_roots_and_limits_each_sibling_group() {
        let urls = ["/a/b", "/a/b", "/a/c", "/m/n", "/m/o", "/"]
            .map(|p| format!("https://test.example{p}"));
        let summary = summarize(
            &urls,
            &PathSummaryOptions {
                min_count: 1,
                max_per_level: 1,
            },
            str::cmp,
        );
        assert_eq!(
            summary
                .paths
                .iter()
                .map(|n| n.path.as_str())
                .collect::<Vec<_>>(),
            ["/a", "/m", "/a/b", "/m/n"]
        );
        assert_eq!(summary.level_summaries.len(), 2);
        assert_eq!(summary.nodes[0].count, 3);
    }
}
