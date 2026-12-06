# Golden fixtures for `vt-assist`

| File | Source | Licence |
| --- | --- | --- |
| `toyota_prius_2010_pt.dbc` | [commaai/opendbc](https://github.com/commaai/opendbc) `opendbc/dbc/toyota_prius_2010_pt.dbc` at commit `7ee5b97b6e8b6d456c2c257bf55ec481d99de42c` | MIT, Copyright (c) 2020, Comma.ai, Inc. (notice below) |
| `di-packagemetadata.NodeSet2.xml` | [OPCFoundation/UA-Nodeset](https://github.com/OPCFoundation/UA-Nodeset) `DI/Opc.Ua.Di.PackageMetadata.NodeSet2.xml` at commit `ed0b821f6a6f1f0c440c442ed95a9146ae8b7f8d` | MIT, Copyright (c) 2005-2026, OPC Federation AISBL (notice below) |
| `acme_vfd.eds` | hand-written. OpENer's sample EDS was considered, but its stack licence adds ODVA terms beyond BSD, so it is not copied here | this repository's |
| `boiler.NodeSet2.xml` | hand-written: instance variables, a type with a declared member, a property | this repository's |
| `ahu.ede.csv` | hand-written, BIG-EU EDE 2.3 layout | this repository's |
| `acme-io.gsdml.xml` | hand-written; vendor GSDML files are not clearly redistributable | this repository's |
| `power-meter-registers.csv` | hand-written register list: Modicon numbers, a title row, a section row, UInt32 and UInt64 rows, a row without a type | this repository's |
| `pump-skid.xlsx` | hand-written (a minimal xlsx, zero-based hex offsets, a function-code column, starting at row 3) | this repository's |

Each `*.expected` file is the proposal the parser makes, as text. After an
intended change, regenerate them with `UPDATE_GOLDEN=1 cargo test -p vt-assist --test golden`
and review the diff.

## MIT notices

opendbc:

> Copyright (c) 2020, Comma.ai, Inc.
>
> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

UA-Nodeset:

> Copyright (c) 2005-2026, OPC Federation AISBL, All rights reserved.
>
> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
