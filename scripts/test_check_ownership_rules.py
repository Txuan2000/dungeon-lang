import unittest

from check_ownership_rules import problems, quoted, rules

TEXT = """
### O-01. Một
Chữ.
- **Lỗi:** `đã move`
- **Mã:** `use_var`
- **Từ chối:** `ms_a`, `ms_b`
- **Nhận:** `ok`
"""
SAYS = {"ms_a": "biến `x` đã move", "ms_b": "đã move"}


def found(text: str = TEXT, functions=("use_var",), run=("ok",), fail=("ms_a", "ms_b"), says=SAYS):
    return problems(rules(text), set(functions), set(run), set(fail), says.__getitem__)


class Rules(unittest.TestCase):
    def test_a_complete_rule_has_no_problem(self):
        self.assertEqual(found(), [])

    def test_code_holding_a_backtick(self):
        self.assertEqual(quoted("``biến của `for` ``, `a`"), ["biến của `for`", "a"])

    def test_every_missing_piece_is_named(self):
        for changed in (found(functions=()), found(run=()), found(fail=("ms_a",)), found(fail=("ms_a", "ms_b", "ms_c")),
                        found(says=SAYS | {"ms_b": "lỗi khác"}), found(TEXT.replace("- **Nhận:** `ok`\n", "")),
                        found(TEXT.replace("`đã move`", "`đã move`, `khác`"))):
            self.assertEqual(len(changed), 1, changed)

    def test_two_rules_cannot_share_a_number(self):
        with self.assertRaises(SystemExit):
            rules(TEXT + TEXT)


if __name__ == "__main__":
    unittest.main()
