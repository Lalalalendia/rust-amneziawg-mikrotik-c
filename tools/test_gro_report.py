import unittest

from gro_report import parse_report


class GroReportTests(unittest.TestCase):
    def test_on_off_and_fallback(self):
        off = (b"gro-report,outbound,0,10,5,0,5,5,0,1\n"
               b"gro-report,inbound,0,2,0,0,0,0,0,0\n")
        on = (b"gro-report,outbound,1,6,2,1,6,4,2,5\n"
              b"gro-report,inbound,1,2,0,0,0,0,0,0\n")
        self.assertEqual(len(parse_report(off, False)), 2)
        self.assertEqual(len(parse_report(off, True)), 2)
        self.assertEqual(parse_report(on, True)[0][5], 6)
        with self.assertRaises(ValueError):
            parse_report(on, False)

    def test_invalid_ledger(self):
        inbound = b"gro-report,inbound,1,2,0,0,0,0,0,0\n"
        for bad in (
            b"gro-report,outbound,1,1,2,1,6,6,0,5\n",
            b"gro-report,outbound,1,6,2,1,6,3,2,5\n",
            b"gro-report,outbound,1,6,2,0,6,6,0,5\n",
            b"gro-report,outbound,0,6,2,1,6,6,0,5\n",
            b"gro-report,outbound,1,1,1,1,65,65,0,65\n",
            inbound,
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                parse_report(bad + inbound, True)
        with self.assertRaises(ValueError):
            parse_report(inbound, True)


if __name__ == "__main__":
    unittest.main()
