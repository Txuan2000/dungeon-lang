import unittest

from check_two_compilers import difference

OVERFLOW = "panic: tràn ngăn xếp (đệ quy quá sâu)"


class Difference(unittest.TestCase):
    def test_the_same_behaviour(self):
        self.assertIsNone(difference((101, "a", "panic: x"), (101, "a", "panic: x")))

    def test_another_panic_text_exit_code_or_output(self):
        left = (101, "a", "chỉ số ngoài phạm vi: 1")
        for right in [(101, "a", "chỉ số ngoài phạm vi: 3"), (0, "a", left[2]), (101, "b", left[2])]:
            self.assertIsNotNone(difference(left, right))

    def test_how_deep_a_recursion_gets_may_differ_but_what_it_printed_may_not(self):
        self.assertIsNone(difference((101, "0\n", OVERFLOW), (101, "0\n1\n", OVERFLOW)))
        self.assertIsNotNone(difference((101, "0\n", OVERFLOW), (101, "1\n2\n", OVERFLOW)))
        self.assertIsNotNone(difference((101, "0\n", OVERFLOW), (0, "0\n1\n", OVERFLOW)))


if __name__ == "__main__":
    unittest.main()
