import unittest

from check_generator_inventory import Form, declarations


class FormInventory(unittest.TestCase):
    def test_commented_mode_is_not_offered(self):
        page = Form()
        page.feed('<!-- <input name="deploy-mode" value="hidden"> -->'
                  '<input type="radio" name="deploy-mode" value="server" checked>')
        page.close()
        self.assertEqual(page.rows, [(1, "form-radio", "deploy-mode", "server", "checked")])

    def test_preserve_parent_and_empty_select_value(self):
        page = Form()
        page.feed('<select id="example"><option value="" selected></option></select>')
        self.assertEqual(page.rows[-1], (1, "form-option", "example", "(empty)", "selected"))
        with self.assertRaises(ValueError):
            page.feed('<option value="orphan">')

    def test_unnamed_input_is_not_silently_discarded(self):
        with self.assertRaises(ValueError):
            Form().feed('<input type="text">')

    def test_missing_cli_table_is_an_error(self):
        with self.assertRaises(ValueError):
            list(declarations("const OPTIONS = [];"))


if __name__ == "__main__":
    unittest.main()
