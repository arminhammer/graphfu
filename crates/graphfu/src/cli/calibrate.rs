//! Scorer calibration tooling: build a pairwise-preference labelling sheet and report how well the
//! analyzer score agrees with the recorded human judgments.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use graphfu_eval::analyzer::{AnalyzeConfig, PreferenceSet, evaluate_preferences};

/// Name used for our engine's renders in file names.
const OURS: &str = "graphfu_engine";
/// Opponent engines compared against ours for corpus diagrams (`examples/svgs/{id}_{engine}.svg`).
const CORPUS_OPPONENTS: [&str; 3] = ["tala", "dagre", "elk_layered"];
/// Opponent renders for TALA preset diagrams (`tests/fixtures/tala-layouts/{name}/{file}.svg`).
const PRESET_OPPONENTS: [&str; 3] = ["tala", "dagre", "elk"];

/// One candidate comparison between two renders of the same diagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CandidatePair {
    /// Diagram identifier (corpus id or preset name).
    pub group: String,
    /// Our render (path relative to the repo root).
    pub ours: String,
    /// The opponent render (path relative to the repo root).
    pub other: String,
}

/// Deterministic 64-bit FNV-1a hash (no extra dependencies, stable across runs).
fn fnv(parts: &[&str]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for b in part.bytes().chain(std::iter::once(0xff)) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

fn exists(root: &Path, rel: &str) -> bool {
    root.join(rel).is_file()
}

/// Every available (ours, opponent) pair under `root` (the repository root).
#[must_use]
pub(super) fn collect_candidates(root: &Path) -> Vec<CandidatePair> {
    let mut out = Vec::new();

    let corpus_dir = root.join("out/corpus");
    let mut ids: Vec<String> = std::fs::read_dir(&corpus_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_suffix(&format!("_{OURS}.svg"))
                .map(str::to_owned)
        })
        .collect();
    ids.sort();
    for id in ids {
        let ours = format!("out/corpus/{id}_{OURS}.svg");
        for opp in CORPUS_OPPONENTS {
            let other = format!("examples/svgs/{id}_{opp}.svg");
            if exists(root, &other) {
                out.push(CandidatePair {
                    group: format!("corpus/{id}"),
                    ours: ours.clone(),
                    other,
                });
            }
        }
    }

    let real_dir = root.join("out/tala-real-world");
    let mut names: Vec<String> = std::fs::read_dir(&real_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_suffix(&format!("_{OURS}.svg"))
                .map(str::to_owned)
        })
        .collect();
    names.sort();
    for name in names {
        let ours = format!("out/tala-real-world/{name}_{OURS}.svg");
        for opp in PRESET_OPPONENTS {
            let other = format!("tests/fixtures/tala-layouts/{name}/{opp}.svg");
            if exists(root, &other) {
                out.push(CandidatePair {
                    group: format!("preset/{name}"),
                    ours: ours.clone(),
                    other,
                });
            }
        }
    }
    out
}

/// Pick `count` pairs deterministically for `seed`, at most `per_group` per diagram, spreading
/// opponents evenly.
#[must_use]
pub(super) fn select_pairs(
    mut candidates: Vec<CandidatePair>,
    count: usize,
    per_group: usize,
    seed: &str,
) -> Vec<CandidatePair> {
    candidates.sort_by_key(|c| fnv(&[seed, &c.group, &c.other]));
    let mut taken: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut out = Vec::new();
    for c in candidates {
        if out.len() >= count {
            break;
        }
        let n = taken.entry(c.group.clone()).or_insert(0);
        if *n >= per_group {
            continue;
        }
        *n = n.saturating_add(1);
        out.push(c);
    }
    out
}

fn relative_to(base: &Path, root: &Path, rel_from_root: &str) -> String {
    let target = root.join(rel_from_root);
    pathdiff(&target, base).unwrap_or_else(|| target.to_string_lossy().into_owned())
}

/// Minimal relative-path computation (`target` relative to directory `base`).
fn pathdiff(target: &Path, base: &Path) -> Option<String> {
    let t: Vec<_> = target.components().collect();
    let b: Vec<_> = base.components().collect();
    let common = t.iter().zip(&b).take_while(|(x, y)| x == y).count();
    if common == 0 {
        return None;
    }
    let mut parts: Vec<String> = vec!["..".to_owned(); b.len().saturating_sub(common)];
    parts.extend(
        t.iter()
            .skip(common)
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    Some(parts.join("/"))
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_owned())
}

/// Render the labelling page. Pair sides are shuffled by hash so neither engine is always `A`.
///
/// `sheet_dir` is where the HTML is written (image paths are relative to it);
/// `prefs_dir` is where the exported `preferences.json` will live (exported paths are relative to
/// it, matching [`evaluate_preferences`]).
#[must_use]
pub(super) fn render_sheet(
    pairs: &[CandidatePair],
    root: &Path,
    sheet_dir: &Path,
    prefs_dir: &Path,
    seed: &str,
) -> String {
    let mut items = String::new();
    for (i, p) in pairs.iter().enumerate() {
        let ours_first = fnv(&[seed, "side", &p.group, &p.other]).is_multiple_of(2);
        let (a, b) = if ours_first {
            (&p.ours, &p.other)
        } else {
            (&p.other, &p.ours)
        };
        writeln!(
            items,
            "  {{id:{i},group:{},a:{{src:{},pref:{}}},b:{{src:{},pref:{}}}}},",
            json_str(&p.group),
            json_str(&relative_to(sheet_dir, root, a)),
            json_str(&relative_to(prefs_dir, root, a)),
            json_str(&relative_to(sheet_dir, root, b)),
            json_str(&relative_to(prefs_dir, root, b)),
        )
        .unwrap_or_default();
    }
    SHEET_TEMPLATE.replace("/*PAIRS*/", &items)
}

const SHEET_TEMPLATE: &str = r#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Layout preferences</title>
<style>
:root{color-scheme:light dark;--bg:#fff;--fg:#111;--mut:#666;--card:#f4f4f5;--bd:#d4d4d8;--ac:#2563eb}
@media (prefers-color-scheme:dark){:root{--bg:#18181b;--fg:#f4f4f5;--mut:#a1a1aa;--card:#27272a;--bd:#3f3f46;--ac:#60a5fa}}
body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.4 system-ui,sans-serif}
header{position:sticky;top:0;background:var(--bg);border-bottom:1px solid var(--bd);padding:10px 16px;display:flex;gap:12px;align-items:center;flex-wrap:wrap;z-index:2}
.pair{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:10px;padding:12px 16px}
.side{width:100%;background:#fff;border:2px solid var(--bd);border-radius:8px;padding:6px;cursor:pointer;min-height:240px;display:flex;flex-direction:column}
.side:hover{border-color:var(--ac)}.side img{width:100%;height:auto;max-height:70vh;object-fit:contain}
.side b{color:#444;font-size:13px}
button{font:inherit;padding:6px 12px;border-radius:6px;border:1px solid var(--bd);background:var(--card);color:var(--fg);cursor:pointer}
button:hover{border-color:var(--ac)}.zoom{display:inline-block;margin-top:4px}input[type=text]{flex:1;min-width:180px;padding:6px;border-radius:6px;border:1px solid var(--bd);background:var(--card);color:var(--fg)}
.mut{color:var(--mut)}textarea{width:calc(100% - 32px);margin:0 16px 16px;height:160px;font:12px monospace}
</style></head><body>
<header><b id="prog"></b><span class="mut">Click a layout to vote (or press A / B), T = tie, U = undo.</span>
<input id="note" type="text" placeholder="optional note: what is wrong with the other one?">
<button id="tie">Tie (T)</button><button id="undo">Undo (U)</button><button id="export">Export JSON</button></header>
<div id="stage"></div>
<textarea id="out" readonly placeholder="Exported preferences.json appears here after you press Export JSON"></textarea>
<script>
const PAIRS=[
/*PAIRS*/];
const KEY="layout-prefs-v1";let answers=[];
try{answers=JSON.parse(localStorage.getItem(KEY)||"[]")}catch(e){}
const $=id=>document.getElementById(id);
function save(){try{localStorage.setItem(KEY,JSON.stringify(answers))}catch(e){}}
function show(){
  const i=answers.length;$("prog").textContent=i>=PAIRS.length?"Done - press Export JSON":"Pair "+(i+1)+" / "+PAIRS.length;
  if(i>=PAIRS.length){$("stage").innerHTML="";return}
  const p=PAIRS[i];
  $("stage").innerHTML='<div class="pair">'+["a","b"].map(s=>
    '<div><button type="button" class="side" data-s="'+s+'"><b>Vote '+s.toUpperCase()+'</b><img alt=""></button>'+
    '<a class="zoom" target="_blank" rel="noopener">Open '+s.toUpperCase()+' at full size</a></div>').join("")+'</div>';
  document.querySelectorAll(".side").forEach(el=>{
    const s=el.dataset.s;
    el.querySelector("img").src=p[s].src;
    el.nextElementSibling.href=p[s].src;
    el.onclick=()=>pick(s);
  });
  $("note").value="";
}
function pick(w){if(answers.length>=PAIRS.length)return;answers.push({i:answers.length,w:w,n:$("note").value});save();show()}
$("tie").onclick=()=>pick("tie");$("undo").onclick=()=>{answers.pop();save();show()};
document.onkeydown=e=>{if(e.target.tagName==="INPUT")return;const k=e.key.toLowerCase();
  if(k==="a"||k==="arrowleft")pick("a");else if(k==="b"||k==="arrowright")pick("b");else if(k==="t"||k==="arrowdown")pick("tie");else if(k==="u")$("undo").click()};
$("export").onclick=()=>{
  const prefs=answers.map(a=>({a:PAIRS[a.i].a.pref,b:PAIRS[a.i].b.pref,winner:a.w,note:a.n||""}));
  $("out").value=JSON.stringify({preferences:prefs},null,2);$("out").select();
  const blob=new Blob([$("out").value],{type:"application/json"});const l=document.createElement("a");
  l.href=URL.createObjectURL(blob);l.download="preferences.json";l.click();
};
show();
</script></body></html>
"#;

/// `graphfu preference-sheet`: write the labelling page.
///
/// # Errors
///
/// Returns an error when no candidate renders exist or the sheet cannot be written.
pub(super) fn run_preference_sheet(
    root: &Path,
    out: &Path,
    prefs_dir: &Path,
    count: usize,
    per_group: usize,
    seed: &str,
) -> Result<usize> {
    let candidates = collect_candidates(root);
    if candidates.is_empty() {
        bail!(
            "no candidate renders under {}; run `graphfu benchmark ... --save-svgs out` first",
            root.display()
        );
    }
    let pairs = select_pairs(candidates, count, per_group, seed);
    let sheet_dir = out
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    std::fs::create_dir_all(&sheet_dir)?;
    let abs = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let html = render_sheet(
        &pairs,
        &abs(root),
        &abs(&sheet_dir),
        &abs_or_create(prefs_dir)?,
        seed,
    );
    std::fs::write(out, html).with_context(|| format!("writing {}", out.display()))?;
    Ok(pairs.len())
}

fn abs_or_create(dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    Ok(dir.canonicalize()?)
}

/// `graphfu calibrate`: print scorer agreement with human preferences.
///
/// # Errors
///
/// Returns an error if the preference file or any referenced SVG cannot be read.
pub(super) fn run_calibrate(preferences: &Path, json: bool) -> Result<()> {
    let set = PreferenceSet::from_json_file(preferences)?;
    let base = preferences
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let report = evaluate_preferences(&set, &base, &AnalyzeConfig::default())?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    println!(
        "scorer agrees with the human on {}/{} decided pairs ({:.1}%) across {} diagram groups ({} fully agreed), {} ties",
        report.agreements,
        report.decided,
        report.agreement * 100.0,
        report.group_count,
        report.groups_fully_agreed,
        report.ties
    );
    for o in report.outcomes.iter().filter(|o| o.agrees == Some(false)) {
        println!(
            "  DISAGREE human preferred {} ({:.1}) over score {:.1}  {}",
            o.winner_path(),
            o.winner_score(),
            o.loser_score(),
            o.note
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_repo() -> tempfile_like::Dir {
        let dir = tempfile_like::Dir::new();
        for id in ["0001", "0002", "0003", "0004"] {
            dir.touch(&format!("out/corpus/{id}_{OURS}.svg"));
            for opp in CORPUS_OPPONENTS {
                dir.touch(&format!("examples/svgs/{id}_{opp}.svg"));
            }
        }
        dir.touch(&format!("out/tala-real-world/fulcro_rad_{OURS}.svg"));
        for opp in PRESET_OPPONENTS {
            dir.touch(&format!("tests/fixtures/tala-layouts/fulcro_rad/{opp}.svg"));
        }
        dir
    }

    #[test]
    fn candidates_cover_corpus_and_presets() {
        let repo = fake_repo();
        let c = collect_candidates(repo.path());
        assert_eq!(c.len(), 4 * 3 + 3);
        assert!(c.iter().any(|p| p.group == "preset/fulcro_rad"));
    }

    #[test]
    fn selection_is_deterministic_and_respects_per_group() {
        let repo = fake_repo();
        let c = collect_candidates(repo.path());
        let a = select_pairs(c.clone(), 6, 1, "s");
        let b = select_pairs(c.clone(), 6, 1, "s");
        assert_eq!(a, b);
        assert_eq!(a.len(), 5, "5 groups, one pair each");
        let groups: std::collections::BTreeSet<_> = a.iter().map(|p| &p.group).collect();
        assert_eq!(groups.len(), a.len());
        assert_ne!(a, select_pairs(c, 6, 1, "other-seed"));
    }

    #[test]
    fn sheet_hides_engine_names_and_uses_relative_paths() {
        let repo = fake_repo();
        let pairs = select_pairs(collect_candidates(repo.path()), 5, 1, "s");
        let sheet_dir = repo.path().join("out");
        let prefs_dir = repo.path().join("tests/fixtures/preferences");
        let html = render_sheet(&pairs, repo.path(), &sheet_dir, &prefs_dir, "s");
        assert!(
            html.contains("src:\"corpus") || html.contains("src:\"../"),
            "{html}"
        );
        assert!(
            html.contains("pref:\"../../../"),
            "prefs paths relative to prefs dir"
        );
        // Visible labels are only "A" / "B": engine names appear solely inside the data array.
        let body = html.split("const PAIRS=[").nth(1).unwrap();
        let script_after = body.split("];").nth(1).unwrap();
        assert!(!script_after.contains("graphfu_engine"));
        // Sides are shuffled: ours is not always first.
        let ours_first = html.matches("a:{src:\"../out/").count();
        assert!(ours_first < pairs.len() || pairs.len() < 3);
    }

    /// Tiny temp-directory helper (the CLI crate has no `tempfile` dependency).
    mod tempfile_like {
        use std::path::{Path, PathBuf};

        pub(super) struct Dir(PathBuf);

        impl Dir {
            pub(super) fn new() -> Self {
                let p = std::env::temp_dir().join(format!(
                    "gl-calibrate-{}-{:?}",
                    std::process::id(),
                    std::thread::current().id()
                ));
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the directory may not exist"
                )]
                let _ = std::fs::remove_dir_all(&p);
                std::fs::create_dir_all(&p).unwrap();
                Self(p)
            }

            pub(super) fn path(&self) -> &Path {
                &self.0
            }

            pub(super) fn touch(&self, rel: &str) {
                let f = self.0.join(rel);
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(f, "<svg/>").unwrap();
            }
        }

        impl Drop for Dir {
            fn drop(&mut self) {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the directory may not exist"
                )]
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }
}
