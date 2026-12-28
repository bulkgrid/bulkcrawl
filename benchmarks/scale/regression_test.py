"""Check that the offline release gates fail on the intended regressions."""
import unittest

from regression import evaluate, quality


class RegressionTests(unittest.TestCase):
    def test_bad_median_or_one_memory_spike_fails(self):
        good = dict(pages=100000, cpuSeconds=12, peakMiB=87, pagesPerSecond=28000)
        slow = dict(good, pagesPerSecond=2000)
        self.assertEqual(evaluate({"links": [good, slow, good]})[1], [])
        for bad in [slow, dict(good, cpuSeconds=80), dict(good, cpuSeconds=float("nan"))]:
            self.assertTrue(evaluate({"links": [good, bad, bad]})[1])
        self.assertTrue(evaluate({"markdown": [good, dict(good, peakMiB=500), good]})[1])

    def test_growth_and_cold_start_are_independent(self):
        row = dict(pages=40, cpuSeconds=4, healthMs=5, firstMs=900, warmP95Ms=400,
                   peakMiB=500, growthMiB=4)
        self.assertEqual(evaluate({"js": [row]})[1], [])
        for key in ["growthMiB", "healthMs", "firstMs", "warmP95Ms"]:
            self.assertTrue(evaluate({"js": [dict(row, **{key: 10000})]})[1], key)

    def test_missing_late_content_noise_and_lost_links_fail(self):
        origin = "http://127.0.0.1"
        article = "# Field report 3\ndissolved oxygen Ålesund 24 metres sample_count = 17 Sampling methods"
        rendered = article + "\n## Survey results 3\nAll samples passed the final inspection."
        links = [{"href": f"{origin}/archive/{name}"} for name in ("directory", "methods")]

        def validate(text, targets):
            quality({"success": True, "data": {"markdown": {"content": text}, "links": targets}},
                    origin, "js", 3)

        validate(rendered, links)
        for text, targets in [(article, links), (rendered + " Directory menu", links),
                              (rendered, links[1:]), (rendered.replace("Ålesund", ""), links),
                              (rendered.replace("report 3", "report 30"), links)]:
            with self.assertRaises(RuntimeError):
                validate(text, targets)


if __name__ == "__main__":
    unittest.main()
