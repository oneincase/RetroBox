import unittest

from lan_accept import compare, cpu_load


def sample(role):
    return dict(role=role, schema=1, version="test", core="FCEUmm@(SVN)e13f3b0210",
                goal=7200, frames=7200, seq=7200, verified=7199, audio_submitted=100,
                callback_frames=100, error=None, failed=None, moving=True, signal=True,
                pair="a" * 64, av="b" * 64, duration_ms=120000, dropped=0, underruns=0,
                overruns=0, starvation_events=0, frame_gap_us=[17000, 18000, 21000, 25000],
                cache_peaks=[604, 604, 4], gate_wait=dict(p95_us=0, p99_us=0, max_us=0, total_us=0),
                windows=[dict(seq=i * 3600, frames=i * 3600, elapsed_ms=i * 60000,
                              verified=i * 3600 - 61, gate_wait_us=0,
                              underruns=0, overruns=0, starvation_events=0,
                              p99_us=21000, max_us=25000, callback_frames=i * 50)
                         for i in (1, 2)])


def current_sample(role):
    report = sample(role)
    report["presentation"] = dict(visible=True, played=108000, paired=105000, rendered=105000,
                                  video_later=0, playout_us=[81000, 90000, 91000, 92000],
                                  absolute_skew_us=[71000, 81000, 85000, 90000],
                                  render_us=[8000, 12000, 14000, 18000],
                                  render_gap_us=[17000, 20000, 34000, 40000])
    report.update(schema=4, loopback=False, host_on_guest=False, debug_assertions=False, nonzero_output_frames=45,
                  audio_received=1500, audio_submitted=1500, callback_frames=1500,
                  duration_ms=1800000, goal=108000, seq=108000, frames=108000, verified=107999)
    report["windows"] = [
        dict(report["windows"][0], audio_submitted=i*50, audio_received=i*50,
             callback_frames=i*50, seq=i*3600, frames=i*3600, verified=i*3600-61,
             elapsed_ms=i*60000) for i in range(1, 31)
    ]
    for sample_window in [report] + report["windows"]:
        sample_window.update(audio_queue_us=[76000, 90000, 100000, 110000],
                             video_queue_us=[1000, 2000, 3000, 4000])
    return report


class AcceptanceTests(unittest.TestCase):
    def test_desktop_requires_release_and_non_loopback(self):
        host, guest = current_sample("host"), current_sample("guest")
        compare(host, guest, desktop=True)
        for field in ("loopback", "debug_assertions"):
            with self.subTest(field=field), self.assertRaises(ValueError):
                compare(dict(host, **{field: True}), dict(guest, **{field: True}), desktop=True)
        with self.assertRaises(ValueError):
            compare(sample("host"), sample("guest"), desktop=True)

    def test_desktop_rejects_local_or_unverified_interface(self):
        for same in (True, None):
            with self.assertRaises(ValueError):
                compare(current_sample("host"), dict(current_sample("guest"), host_on_guest=same),
                        desktop=True)

    def test_latency_and_window_outliers(self):
        for key, value in (("audio_queue_us", [1, 126000, 127000, 128000]),
                           ("video_queue_us", [1, 2, 18000, 20000]),
                           ("video_queue_us", [1, 2, 3, 2])):
            guest = current_sample("guest")
            guest["windows"][9][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError):
                compare(current_sample("host"), guest)

    def test_matching_reports_can_both_have_missing_pcm(self):
        for field, value in (("audio_submitted", 1499), ("nonzero_output_frames", 0)):
            with self.subTest(field=field), self.assertRaises(ValueError):
                compare(*(dict(current_sample(r), **{field: value}) for r in ("host", "guest")))
        guest = current_sample("guest")
        guest["windows"][2]["audio_submitted"] = 149
        with self.assertRaises(ValueError):
            compare(current_sample("host"), guest)

    def test_reject_partial_or_slow_presentation(self):
        for key, value in dict(played=107999, paired=1, video_later=-1,
                               render_gap_us=[1, 2, 51000, 52000],
                               absolute_skew_us=[1, 126000, 127000, 128000]).items():
            guest = current_sample("guest")
            guest["presentation"][key] = value
            with self.subTest(field=key), self.assertRaises(ValueError):
                compare(current_sample("host"), guest)

    def test_desktop_must_render(self):
        host, guest = current_sample("host"), current_sample("guest")
        for report in (host, guest):
            report["presentation"].update(visible=False, rendered=0, paired=0)
        compare(host, guest)
        with self.assertRaises(ValueError):
            compare(host, guest, desktop=True)

    def test_requested_render_rejects_legacy_binary_and_fractional_counts(self):
        with self.assertRaises(ValueError):
            compare(sample("host"), sample("guest"), render=True)
        guest = current_sample("guest")
        guest["presentation"].update(paired=105000.5, rendered=105000.5)
        with self.assertRaises(ValueError):
            compare(current_sample("host"), guest, render=True)

    def test_mixed_load_incomplete(self):
        from lan_mixed_load import validate
        validate([20, 5, 10], 128, 60)
        for counts, indexed, elapsed in (([3, 1, 2], 128, 60), ([3, 4, 5], 0, 60),
                                         ([3, 4, 5], 128, 93)):
            with self.assertRaises(ValueError):
                validate(counts, indexed, elapsed)

    def test_load_limits(self):
        for workers, frames in ((-1, 600), (33, 600), (1, 108600)):
            with self.assertRaises(ValueError), cpu_load(workers, frames):
                self.fail("unbounded load accepted")

    def test_complete(self):
        compare(sample("host"), sample("guest"))

    def test_wrong_pair_or_incomplete(self):
        for key, value in dict(role="host", pair="f"*64, av="c"*64, version="other",
                               core="other", dropped=1, verified=7139, error="timeout",
                               failed=0, signal=False, frames=7199, windows=[]).items():
            with self.subTest(field=key), self.assertRaises(ValueError):
                compare(sample("host"), dict(sample("guest"), **{key: value}))

    def test_window_regression_and_cache_bounds(self):
        for field, value in dict(gate_wait_us=-1, verified=59, underruns=1).items():
            report = sample("guest")
            report["windows"][1][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                compare(sample("host"), report)
        with self.assertRaises(ValueError):
            compare(sample("host"), dict(sample("guest"), cache_peaks=[614, 604, 4]))

    def test_quality_failures(self):
        for field in ("underruns", "overruns", "starvation_events"):
            with self.subTest(field=field), self.assertRaises(ValueError):
                compare(sample("host"), dict(sample("guest"), **{field: 1}))
        for key, value in dict(callback_frames=50, p99_us=35000, max_us=101000,
                               elapsed_ms=125000).items():
            report = sample("host")
            report["windows"][1][key] = value
            with self.subTest(field=key), self.assertRaises(ValueError):
                compare(report, sample("guest"))


if __name__ == "__main__":
    unittest.main()
