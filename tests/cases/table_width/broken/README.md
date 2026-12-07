# Broken

| Setting       | What it does                                                                                     |
| ------------- | ------------------------------------------------------------------------------------------------ |
| `max_chars`   | The widest a line of a table may be.                                                             |

The line of dashes is the widest line of this one:

| a | b |
| ------------------------------------------------------------------------------------------------------- | - |

> | Quoted | A table in a quote counts its marker, which puts this line at 101 characters.          |
> | ------ | -------------------------------------------------------------------------------------- |

| Exactly | One hundred characters wide, which the limit allows, so this table passes.             |
| ------- | -------------------------------------------------------------------------------------- |
