"""Recompute the live quality scores from public phrase counts, offline."""
import csv
from collections import defaultdict
from pathlib import Path
from statistics import mean, median
from urllib.parse import urlsplit

RESULTS = Path(__file__).with_name("results")
CRAWLERS = ("Bulkcrawl", "Firecrawl Local", "Crawl4AI")
ROUNDS = {"sequential": 3, "concurrent": 6}


def records(name):
    prefix = "2026-12-23" if name == "sites" else "2026-12-23-automatic"
    with (RESULTS / f"{prefix}-{name}.csv").open(encoding="utf-8", newline="") as stream:
        return list(csv.DictReader(stream))


def scores(visits):
    """Count failures as zero. For shared scores, weight each site equally."""
    all_f1, any_status = [], []
    shared = defaultdict(list)
    for row in visits:
        ref, out, hits = (int(row[key]) for key in ("reference", "output", "overlap"))
        if ref <= 0 or not 0 <= hits <= min(ref, out):
            raise ValueError(f"Invalid phrase counts for {row['site']}")
        f1 = 2 * hits / (ref + out)
        all_f1.append(f1 if row["usable"] == "1" else 0)
        any_status.append(f1 if row["reported"] == "1" else 0)
        if row["shared"] == "1":
            shared[row["site"]].append((f1, hits / ref, hits / max(out, 1)))

    def site_average(index):
        return mean(median(v[index] for v in group) for group in shared.values())

    return (mean(all_f1), site_average(0), site_average(1), site_average(2), mean(any_status))


def structure(visits, field):
    """Pool the two primary modes and give each eligible site one vote."""
    by_site = defaultdict(list)
    for row in visits:
        if row["mode"] not in ("sequential", "concurrent") or row["shared"] != "1":
            continue
        total, matched = int(row[field]), int(row["matched_" + field])
        if not 0 <= matched <= total:
            raise ValueError(f"Invalid {field} counts for {row['site']}")
        if total:
            by_site[row["site"]].append(matched / total)
    return len(by_site), mean(median(v) for v in by_site.values())


def summarize():
    sites = {urlsplit(row["url"]).hostname for row in records("sites")}
    visits = records("phrases")
    sessions = records("sessions")
    rounds_by_mode = ROUNDS
    expected = len(CRAWLERS) * sum(rounds_by_mode.values())
    if len(sites) != 20 or len(visits) != expected * len(sites) or len(sessions) != expected:
        raise ValueError("Incomplete live study")
    references = {}
    for row in visits:
        if any(row[key] not in {"0", "1"} for key in ("usable", "shared", "reported")):
            raise ValueError("Invalid inclusion flag")
        if references.setdefault(row["site"], row["reference"]) != row["reference"]:
            raise ValueError(f"Reference changed for {row['site']}")
    for mode, rounds in rounds_by_mode.items():
        by_crawler = defaultdict(list)
        for number in range(1, rounds + 1):
            def in_round(row):
                return row["mode"] == mode and int(row["round"]) == number

            group = [v for v in visits if in_round(v)]
            for crawler in CRAWLERS:
                rows = [v for v in group if v["crawler"] == crawler]
                if len(rows) != len(sites) or {v["site"] for v in rows} != sites:
                    raise ValueError(f"Missing or duplicate visit for {mode} {number} {crawler}")
                session, = [s for s in sessions if in_round(s) and s["crawler"] == crawler]
                if sum(int(v["usable"]) for v in rows) != int(session["usable"]):
                    raise ValueError(f"Session count mismatch for {mode} {number} {crawler}")
                by_crawler[crawler].extend(rows)

            failed = {v["site"] for v in group if v["usable"] == "0"}
            for v in group:
                usable = v["reported"] == "1" and v["status"] == "200"
                if v["usable"] != str(int(usable)) or v["shared"] != str(int(v["site"] not in failed)):
                    raise ValueError(f"Invalid inclusion flags for {mode} {number} {v['site']}")
        for crawler, rows in by_crawler.items():
            n = sum(int(v["usable"]) for v in rows)
            yield (mode, crawler, f"{n}/{len(rows)}", *(f"{value:.2%}" for value in scores(rows)))


if __name__ == "__main__":
    print("Mode", "Crawler", "Usable", "All F1", "Shared F1", "Recall", "Precision", "Any status F1", sep="\t")
    for result in summarize():
        print(*result, sep="\t")
    print("Crawler", "Element", "Sites", "Shared recall", sep="\t")
    visits = records("phrases")
    for crawler in CRAWLERS:
        rows = [row for row in visits if row["crawler"] == crawler]
        for field in ("headings", "links", "pre"):
            count, recall = structure(rows, field)
            print(crawler, field, count, f"{recall:.2%}", sep="\t")
