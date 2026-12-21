#!/usr/bin/env python3
"""Regression cases for active gettext keys, independent of real catalogues."""
import runpy
import tempfile
import unittest
from pathlib import Path

check = runpy.run_path(str(Path(__file__).with_name('check-po-placeholders.py')))
fixture = 'msgctxt "button"\nmsgid "one"\nmsgid_plural "many"\nmsgstr[0] "x"\n'


class Keys(unittest.TestCase):
    def test_catalogue_identity(self):
        expected = {('button', 'one', 'many')}
        for text, failures in [
            (fixture + 'msgid "extra"\nmsgstr "y"\n', 1),
            ('', 1),
            (fixture.replace('button', 'menu'), 2),
            (fixture.replace('many', 'others'), 2),
            (fixture.replace('"many"', '"ma"\n"ny"') + '#~ msgid "extra"\n#~ msgstr "y"\n', 0),
        ]:
            with self.subTest(text=text), tempfile.TemporaryDirectory() as directory:
                path = Path(directory) / 'sample.po'
                path.write_text(text, encoding='utf-8')
                self.assertEqual(len(list(check['problems'](path, expected))), failures)


if __name__ == '__main__':
    unittest.main()
