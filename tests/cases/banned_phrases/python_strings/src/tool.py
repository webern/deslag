#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""We delve into the module, in its docstring."""

import os  # We delve here, after code.

URL = "https://example.com/#delve"
NOTE = 'We delve in a string that is a value'


class Tool:
    r'''We delve into the class.

    The second paragraph does not delve.
    '''

    def run(self, x):
        """Run it."""
        # We delve in a whole-line comment.
        label = f"{x['delve']} # delve in an f-string"
        b"We delve in bytes"
        f"We delve in an f-string statement"
        return label  # noqa: delve
