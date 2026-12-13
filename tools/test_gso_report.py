import unittest

from gso_report import parse_report


class GsoReportTests(unittest.TestCase):
    def test_on_and_off(self):
        off = (b"gso-report,outbound,0,0,0,0,0,3,20,0\n"
               b"gso-report,inbound,0,0,0,0,0,1,1,0\n")
        self.assertEqual(len(parse_report(off, False, 8)), 2)
        on = (b"gso-report,outbound,5,3,18,1,1,2,9,0\n"
              b"gso-report,inbound,0,0,0,0,0,1,1,0\n")
        self.assertEqual(parse_report(on, True, 8)[0][3], 18)
        with self.assertRaises(ValueError):
            parse_report(on, False, 8)

    def test_invalid_ledgers(self):
        valid = b"gso-report,inbound,0,0,0,0,0,1,1,0\n"
        for bad in (
            b"gso-report,outbound,4,3,18,1,1,2,9,0\n",
            b"gso-report,outbound,1,1,9,0,0,0,0,0\n",
            b"gso-report,outbound,0,0,0,0,0,1,9,0\n",
            b"gso-report,outbound,0,0,0,0,0,0,0,9\n",
            valid,
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                parse_report(bad + valid, True, 8)
        with self.assertRaises(ValueError):
            parse_report(valid, True, 8)


if __name__ == "__main__":
    unittest.main()
