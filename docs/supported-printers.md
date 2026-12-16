# Supported printers

The built-in database lists 198 models from 25 vendors. Run `lumislice-cli --list-printers` to see them all with their ids.

Native writer/reader coverage is **184 profiles**: 106 previously supported plus 78 newly integrated defaults. The remaining **14 profiles** are explicitly blocked: 12 Carima models whose default is `crmaslice`, plus PioNext D158 and D160 whose default is `cxline`. See [Format writer limitations](format-writer-limitations.md) for the exact IDs, source citations, and unblock requirements. Declared compatible formats are selectable only when a writer exists; this includes `pws` for Anycubic Photon and `qdt` for EMAKE3D Galaxy 1. Phrozen's `slc` alternate remains unavailable for the documented lack of a printer-specific specification.

- **Anycubic** (29): Photon, Photon D2, Photon M3, Photon M3 Max, Photon M3 Plus, Photon M3 Premium, Photon Mono, Photon Mono 2, Photon Mono 4, Photon Mono 4 Ultra, Photon Mono 4K, Photon Mono M5, Photon Mono M5s, Photon Mono M5s Pro, Photon Mono M7, Photon Mono M7 Max, Photon Mono M7 Pro, Photon Mono SE, Photon Mono X, Photon Mono X 6K, Photon Mono X2, Photon Mono X6Ks, Photon P1, Photon P1 Max, Photon S, Photon SQ, Photon Ultra, Photon X, Photon Zero
- **Elegoo** (26): Jupiter, Jupiter 2, Jupiter Se, Mars, Mars 2, Mars 2 Pro, Mars 3, Mars 3 Pro, Mars 4, Mars 4 Dlp, Mars 4 Max, Mars 4 Ultra, Mars 5, Mars 5 Ultra, Mars C, Mars Pro, Saturn, Saturn 2, Saturn 3, Saturn 3 Ultra, Saturn 4, Saturn 4 Ultra, Saturn 4 Ultra 16K, Saturn 5 Ultra, Saturn 8K, Saturn S
- **EPAX** (26): DX1 PRO, DX10 PRO 5K, DX10 PRO 8K/8KW, E10 14K, E10 14KW, E10 16K, E10 4K, E10 5K, E10 8K, E6, X1, X1-4K, X1-4KS, X1-9K, X10 14KW, X10 16K, X10 2K Color, X10 4K, X10 5K, X10 8K/8kW, X133 4K, X133 6K, X133 7K, X156 4K Color, X160 8K, X1K
- **Phrozen** (22): Shuffle, Shuffle 4K, Shuffle Lite, Shuffle XL, Shuffle XL Lite, Sonic, Sonic 4K, Sonic Mega 8K, Sonic Mega 8K S, Sonic Mega 8K V2, Sonic Mighty 12K, Sonic Mighty 4K, Sonic Mighty 8K, Sonic Mighty Revo, Sonic Mighty Revo 16K, Sonic Mighty Revo 16K Max, Sonic Mini, Sonic Mini 4K, Sonic Mini 8K, Sonic Mini 8K S, Sonic XL 4K, Transform
- **Creality** (17): HALOT-LITE, HALOT-MAGE, HALOT-MAGE PRO, HALOT-MAGE S, HALOT-ONE, HALOT-ONE PLUS, HALOT-ONE PRO, HALOT-PLAY, HALOT-R6, HALOT-RAY, HALOT-SKY 2025, HALOT-X1, HALOT-X1 Max, HALOT-X1 Neo, LD-002H, LD-002R, LD-006
- **Carima** (13): DM400, IMC-110, IMC-57, IMC-76, IMC-96, IMD-110, IMD-124, IMD-57, IMD-76, IMD-96, IML, LM1, X1
- **Nova3D** (8): Bene6, Whale2, Whale2 Pro, Whale3 Pro, Whale3 SE, Whale3 Super-14k, Whale3 Ultra-14k, Whale4
- **PIOCREAT** (7): C01, C02, HALOT-SKY 2025, HALOT-X1, HALOT-X1 Max, PioNext Mini, PioNext Ultra
- **HIFUN** (5): HF-L1-9K, HF-L3-14K, HF-L3-14K PRO, HF-L5-7K, HF-L6-8K
- **Peopoly** (5): Phenom, Phenom L, Phenom Noir, Phenom Prime, Phenom XXL
- **QIDI** (5): 6.08 mono, i-box mono, S-box, Shadow5.5s, Shadow6.0 Pro
- **PioNext** (4): C01, D158, D160, DJ89 PLUS
- **Uniformation** (4): GK3, GK3 Pro, GK3 Ultra, GKtwo
- **WanHao** (4): CGR MINI MONO, CGR MONO, D7, D8
- **EMAKE3D** (3): Galaxy 1, Megalabs 1, Stellar 1
- **Flashforge** (3): Explorer Max, Foto 6.0, Foto 8.9
- **Longer 3D** (3): Orange10, Orange30, Orange4K
- **Voxelab** (3): Ceres 8.9, Polaris 5.5, Proxima 6
- **ApexMaker** (2): X1, X1 mini
- **EvoDent** (2): E128, E230
- **Newbie Box** (2): Kylin Two, Phoenix One
- **SparkMaker** (2): FHD, Original
- **JAMG HE** (1): Sonic Mighty Revo 16k
- **LYNcase** (1): LYN cast LY-01
- **Zortrax** (1): Inkspire
