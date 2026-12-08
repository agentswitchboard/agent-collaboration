# Round 7 measurements

OBSERVED — Seconds use the injected clock. A **≥** denotes censoring at the existing Round 6 deadline. A missing phase listed with no duration means no request existed. Arithmetic uses the original observed staged prefix for continuation. The isolated columns show the fastest completed controller per row and the same library/controller at the saved loss-state cursor.

## Composed phases versus a single-stream transfer

| Journey | Phase | First miss? | Start–end, s | Outcome | Arithmetic, s | Isolated matched, s | Isolated same controller, s | Ratio arithmetic / isolated | Fresh seed, s | Packet trace |
|---|---|---|---:|---|---:|---:|---:|---:|---:|---|
| [quinn-cubic-phone-baseline-29](results/journey/quinn-cubic-phone-baseline-29.trace) | open | — | 0.000–0.915 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-29-0-loss.csv) | 0.916 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.4 ms mean down FIFO |
| [quinn-cubic-phone-baseline-29](results/journey/quinn-cubic-phone-baseline-29.trace) | read | — | 0.938–5.057 | ok | 0.667 | [1.079 quinn/bbr](results/oracle/quinn-bbr-phone-read-29-0-loss-10410974905049905391:9176198325376638981:0:0.csv) | 1.240 | 6.2× / 3.8× | 1.121 | staged 0/0/0/0→29093/40186/21279/0 · 1553 ms bulk gate · 0 ms writer pending · PTO 0/0 · 2.0 ms mean down FIFO |
| [quinn-cubic-phone-baseline-29](results/journey/quinn-cubic-phone-baseline-29.trace) | resume | yes | 25.603–47.603 | page_prefix_needs_retry | 2.123 | [2.769 quinn/bbr](results/oracle/quinn-bbr-phone-resume-29-0-loss-10402947284240998494:11692330277231988961:0:0.csv) | 3.009 | ≥10.4× / ≥7.9× | 2.814 | staged 29093/40186/21279/0→29093/40186/21279/12288 · 21997 ms bulk gate · 0 ms writer pending · PTO 0/0 · 3.9 ms mean down FIFO |
| [quinn-cubic-phone-baseline-29](results/journey/quinn-cubic-phone-baseline-29.trace) | focus | — | 50.603–58.603 | focus_window_needs_retry | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-29-0-loss-13794280562367725837:12723831787582868334:0:0.csv) | 0.303 | ≥26.5× / ≥26.4× | 0.303 | staged 29093/40186/21279/12288→29093/40186/21279/12288 · 151 ms bulk gate · 0 ms writer pending · PTO 0/0 · 4.6 ms mean down FIFO · focus reply +0.528 s; 8042/16918 session B fragments |
| [quinn-cubic-phone-baseline-83](results/journey/quinn-cubic-phone-baseline-83.trace) | open | — | 0.000–0.915 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-83-0-loss.csv) | 0.916 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.4 ms mean down FIFO |
| [quinn-cubic-phone-baseline-83](results/journey/quinn-cubic-phone-baseline-83.trace) | read | — | 0.938–5.515 | ok | 0.667 | [1.342 quinn/bbr](results/oracle/quinn-bbr-phone-read-83-0-loss-10547482682298962276:9360270069283916008:0:0.csv) | 1.641 | 6.9× / 3.4× | 1.151 | staged 0/0/0/0→29093/40186/21279/0 · 2204 ms bulk gate · 0 ms writer pending · PTO 0/0 · 3.2 ms mean down FIFO |
| [quinn-cubic-phone-baseline-83](results/journey/quinn-cubic-phone-baseline-83.trace) | resume | yes | 24.547–46.547 | page_prefix_needs_retry | 2.107 | [3.674 quiche/bbr2](results/oracle/quiche-bbr2-phone-resume-83-4096-loss-7080675799028946837:1609399588178591375:0:0.csv) | 13.229 | ≥10.4× / ≥6.0× | 2.997 | staged 29093/40186/21279/4096→29093/40186/21279/4096 · 22000 ms bulk gate · 0 ms writer pending · PTO 1/1 · 4.5 ms mean down FIFO |
| [quinn-cubic-phone-baseline-83](results/journey/quinn-cubic-phone-baseline-83.trace) | focus | — | 49.547–57.547 | focus_window_needs_retry | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-83-0-loss-13788198527259244330:7732701407271021508:0:0.csv) | 0.303 | ≥26.5× / ≥26.4× | 0.303 | staged 29093/40186/21279/4096→29093/40186/21279/4096 · 151 ms bulk gate · 0 ms writer pending · PTO 0/0 · 3.5 ms mean down FIFO · focus reply +0.320 s; 11282/16566 session B fragments |
| [quinn-cubic-phone-baseline-181](results/journey/quinn-cubic-phone-baseline-181.trace) | open | — | 0.000–0.915 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-181-0-loss.csv) | 0.916 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.4 ms mean down FIFO |
| [quinn-cubic-phone-baseline-181](results/journey/quinn-cubic-phone-baseline-181.trace) | read | — | 0.938–4.978 | ok | 0.667 | [1.079 quinn/bbr](results/oracle/quinn-bbr-phone-read-181-0-loss-16692998904744888824:1840138801054117890:0:0.csv) | 1.240 | 6.1× / 3.7× | 1.074 | staged 0/0/0/0→29093/40186/21279/0 · 2051 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.7 ms mean down FIFO |
| [quinn-cubic-phone-baseline-181](results/journey/quinn-cubic-phone-baseline-181.trace) | resume | — | 23.696–41.887 | ok | 2.123 | [3.145 quinn/bbr](results/oracle/quinn-bbr-phone-resume-181-0-loss-9087183315125314319:16551492062549427689:0:0.csv) | 5.953 | 8.6× / 5.8× | 3.047 | staged 29093/40186/21279/0→29093/40186/21279/450000 · 15499 ms bulk gate · 0 ms writer pending · PTO 3/5 · 4.6 ms mean down FIFO |
| [quinn-cubic-phone-baseline-181](results/journey/quinn-cubic-phone-baseline-181.trace) | focus | — | 42.206–47.107 | ok | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-181-0-loss-13390125431317996044:8356879508721109032:0:0.csv) | 0.303 | 16.3× / 16.2× | 0.303 | staged 29093/40186/21279/450000→29093/40186/21279/450000 · 151 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.3 ms mean down FIFO · focus reply +0.335 s; 14120/14119 session B fragments |
| [quinn-bbr-phone-baseline-29](results/journey/quinn-bbr-phone-baseline-29.trace) | open | — | 0.000–0.915 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-29-0-loss.csv) | 0.916 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.4 ms mean down FIFO |
| [quinn-bbr-phone-baseline-29](results/journey/quinn-bbr-phone-baseline-29.trace) | read | — | 0.938–2.315 | ok | 0.667 | [1.079 quinn/bbr](results/oracle/quinn-bbr-phone-read-29-0-loss-10410974905049905391:9176198325376638981:0:0.csv) | 1.079 | 2.1× / 1.3× | 1.121 | staged 0/0/0/0→29093/40186/21279/0 · 702 ms bulk gate · 0 ms writer pending · PTO 0/0 · 19.8 ms mean down FIFO |
| [quinn-bbr-phone-baseline-29](results/journey/quinn-bbr-phone-baseline-29.trace) | resume | — | 22.299–24.269 | ok | 1.465 | [2.389 quinn/bbr](results/oracle/quinn-bbr-phone-resume-29-162619-loss-17941606933878122865:11405462311380452064:0:0.csv) | 2.389 | 1.3× / 0.8× | 2.607 | staged 29093/40186/21279/162619→29093/40186/21279/450000 · 1691 ms bulk gate · 0 ms writer pending · PTO 0/0 · 41.5 ms mean down FIFO |
| [quinn-bbr-phone-baseline-29](results/journey/quinn-bbr-phone-baseline-29.trace) | focus | — | 24.780–27.290 | ok | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-29-0-loss-4627130627193787905:15504730387208036407:0:0.csv) | 0.303 | 8.3× / 8.3× | 0.303 | staged 29093/40186/21279/450000→29093/40186/21279/450000 · 151 ms bulk gate · 0 ms writer pending · PTO 0/0 · 8.9 ms mean down FIFO · focus reply +0.658 s; 8336/8310 session B fragments |
| [quinn-bbr-phone-baseline-83](results/journey/quinn-bbr-phone-baseline-83.trace) | open | — | 0.000–0.915 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-83-0-loss.csv) | 0.916 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.4 ms mean down FIFO |
| [quinn-bbr-phone-baseline-83](results/journey/quinn-bbr-phone-baseline-83.trace) | read | — | 0.938–2.562 | ok | 0.667 | [1.342 quinn/bbr](results/oracle/quinn-bbr-phone-read-83-0-loss-10547482682298962276:9360270069283916008:0:0.csv) | 1.342 | 2.4× / 1.2× | 1.151 | staged 0/0/0/0→29093/40186/21279/0 · 952 ms bulk gate · 0 ms writer pending · PTO 0/0 · 27.6 ms mean down FIFO |
| [quinn-bbr-phone-baseline-83](results/journey/quinn-bbr-phone-baseline-83.trace) | resume | — | 23.956–27.753 | ok | 1.941 | [2.556 quinn/bbr](results/oracle/quinn-bbr-phone-resume-83-45056-loss-15039848210937506597:13606495527724652553:0:0.csv) | 2.556 | 2.0× / 1.5× | 2.917 | staged 29093/40186/21279/45056→29093/40186/21279/450000 · 3047 ms bulk gate · 0 ms writer pending · PTO 0/0 · 38.6 ms mean down FIFO |
| [quinn-bbr-phone-baseline-83](results/journey/quinn-bbr-phone-baseline-83.trace) | focus | — | 28.072–30.863 | ok | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-83-0-loss-11296512987353549069:2505422714986648902:0:0.csv) | 0.303 | 9.3× / 9.2× | 0.303 | staged 29093/40186/21279/450000→29093/40186/21279/450000 · 151 ms bulk gate · 0 ms writer pending · PTO 0/0 · 4.1 ms mean down FIFO · focus reply +0.304 s; 9892/9408 session B fragments |
| [quinn-bbr-phone-baseline-181](results/journey/quinn-bbr-phone-baseline-181.trace) | open | — | 0.000–0.915 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-181-0-loss.csv) | 0.916 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.4 ms mean down FIFO |
| [quinn-bbr-phone-baseline-181](results/journey/quinn-bbr-phone-baseline-181.trace) | read | — | 0.938–1.985 | ok | 0.667 | [1.079 quinn/bbr](results/oracle/quinn-bbr-phone-read-181-0-loss-16692998904744888824:1840138801054117890:0:0.csv) | 1.079 | 1.6× / 1.0× | 1.074 | staged 0/0/0/0→29093/40186/21279/0 · 701 ms bulk gate · 0 ms writer pending · PTO 0/0 · 23.5 ms mean down FIFO |
| [quinn-bbr-phone-baseline-181](results/journey/quinn-bbr-phone-baseline-181.trace) | resume | — | 23.628–28.324 | ok | 1.957 | [2.707 quinn/cubic](results/oracle/quinn-cubic-phone-resume-181-40960-loss-8004158631104750414:1148408503157002172:0:1.csv) | 2.723 | 2.4× / 1.7× | 2.783 | staged 29093/40186/21279/40960→29093/40186/21279/450000 · 4281 ms bulk gate · 0 ms writer pending · PTO 0/1 · 40.1 ms mean down FIFO |
| [quinn-bbr-phone-baseline-181](results/journey/quinn-bbr-phone-baseline-181.trace) | focus | — | 28.643–33.085 | ok | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-181-0-loss-8090851202223316512:6279825398154396216:0:0.csv) | 0.303 | 14.7× / 14.7× | 0.303 | staged 29093/40186/21279/450000→29093/40186/21279/450000 · 151 ms bulk gate · 0 ms writer pending · PTO 2/2 · 3.6 ms mean down FIFO · focus reply +0.304 s; 10518/9598 session B fragments |
| [quiche-cubic-phone-baseline-29](results/journey/quiche-cubic-phone-baseline-29.trace) | open | — | 0.000–0.926 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-29-0-loss.csv) | 0.927 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.3 ms mean down FIFO |
| [quiche-cubic-phone-baseline-29](results/journey/quiche-cubic-phone-baseline-29.trace) | read | yes | 0.949–8.900 | reading_needs_coverage | 0.667 | [1.137 quinn/bbr](results/oracle/quinn-bbr-phone-read-29-0-loss-374980527369621451:11313914943951700366:0:0.csv) | 1.615 | ≥11.9× / ≥7.0× | 1.121 | staged 0/0/0/0→8192/8192/4096/0 · 2410 ms bulk gate · 5586 ms writer pending · PTO 0/7 · 0.5 ms mean down FIFO |
| [quiche-cubic-phone-baseline-29](results/journey/quiche-cubic-phone-baseline-29.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quiche-cubic-phone-baseline-29](results/journey/quiche-cubic-phone-baseline-29.trace) | focus | — | 30.896–38.896 | focus_window_needs_retry | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-29-0-loss-12348683963073813570:11818253999861772303:0:0.csv) | 0.303 | ≥26.5× / ≥26.4× | 0.303 | staged 29093/28672/21279/0→29093/28672/21279/0 · 0 ms bulk gate · 150 ms writer pending · PTO 0/6 · 1.0 ms mean down FIFO · focus reply +0.506 s; 5148/10349 session B fragments |
| [quiche-cubic-phone-baseline-83](results/journey/quiche-cubic-phone-baseline-83.trace) | open | — | 0.000–0.926 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-83-0-loss.csv) | 0.927 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/1 · 0.3 ms mean down FIFO |
| [quiche-cubic-phone-baseline-83](results/journey/quiche-cubic-phone-baseline-83.trace) | read | yes | 0.949–8.900 | reading_needs_coverage | 0.667 | [1.095 quinn/bbr](results/oracle/quinn-bbr-phone-read-83-0-loss-8433907586860005168:12763426992176044355:1:0.csv) | 2.813 | ≥11.9× / ≥7.3× | 1.151 | staged 0/0/0/0→20480/16384/12465/0 · 1949 ms bulk gate · 4494 ms writer pending · PTO 4/4 · 0.6 ms mean down FIFO |
| [quiche-cubic-phone-baseline-83](results/journey/quiche-cubic-phone-baseline-83.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quiche-cubic-phone-baseline-83](results/journey/quiche-cubic-phone-baseline-83.trace) | focus | — | 24.377–29.632 | ok | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-83-0-loss-4194759462287733826:15233435526870209351:0:0.csv) | 0.303 | 17.4× / 17.3× | 0.303 | staged 24576/24576/21279/0→24576/24576/21279/0 · 0 ms bulk gate · 149 ms writer pending · PTO 0/0 · 0.2 ms mean down FIFO · focus reply +0.309 s; 8256/8176 session B fragments |
| [quiche-cubic-phone-baseline-181](results/journey/quiche-cubic-phone-baseline-181.trace) | open | — | 0.000–0.926 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-181-0-loss.csv) | 0.927 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.3 ms mean down FIFO |
| [quiche-cubic-phone-baseline-181](results/journey/quiche-cubic-phone-baseline-181.trace) | read | yes | 0.949–8.900 | reading_needs_coverage | 0.667 | [1.392 quinn/bbr](results/oracle/quinn-bbr-phone-read-181-0-loss-10997796427836400766:405755572945112167:0:0.csv) | 1.398 | ≥11.9× / ≥5.7× | 1.074 | staged 0/0/0/0→24576/16384/15696/0 · 226 ms bulk gate · 3119 ms writer pending · PTO 2/2 · 0.7 ms mean down FIFO |
| [quiche-cubic-phone-baseline-181](results/journey/quiche-cubic-phone-baseline-181.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quiche-cubic-phone-baseline-181](results/journey/quiche-cubic-phone-baseline-181.trace) | focus | — | 24.235–30.216 | ok | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-181-0-loss-2840238380295132776:14129550156729541999:0:0.csv) | 0.303 | 19.8× / 19.7× | 0.303 | staged 29093/32768/21279/0→29093/32768/21279/0 · 0 ms bulk gate · 150 ms writer pending · PTO 2/4 · 0.6 ms mean down FIFO · focus reply +0.321 s; 8486/8129 session B fragments |
| [quiche-bbr2-phone-baseline-29](results/journey/quiche-bbr2-phone-baseline-29.trace) | open | — | 0.000–0.929 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-29-0-loss.csv) | 0.927 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.2 ms mean down FIFO |
| [quiche-bbr2-phone-baseline-29](results/journey/quiche-bbr2-phone-baseline-29.trace) | read | — | 0.955–2.885 | ok | 0.667 | [1.344 quinn/bbr](results/oracle/quinn-bbr-phone-read-29-0-loss-6459567029457540601:99926634920234666:0:1.csv) | 2.088 | 2.9× / 1.4× | 1.121 | staged 0/0/0/0→29093/40186/21279/0 · 327 ms bulk gate · 783 ms writer pending · PTO 0/2 · 0.8 ms mean down FIFO |
| [quiche-bbr2-phone-baseline-29](results/journey/quiche-bbr2-phone-baseline-29.trace) | resume | — | 23.804–28.052 | ok | 1.957 | [2.965 quinn/bbr](results/oracle/quinn-bbr-phone-resume-29-40960-loss-10765163492644090493:3136784858450854033:0:0.csv) | 4.049 | 2.2× / 1.4× | 2.668 | staged 29093/40186/21279/40960→29093/40186/21279/450000 · 2852 ms bulk gate · 808 ms writer pending · PTO 0/1 · 22.1 ms mean down FIFO |
| [quiche-bbr2-phone-baseline-29](results/journey/quiche-bbr2-phone-baseline-29.trace) | focus | — | 28.375–30.743 | ok | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-29-0-loss-9310158028956722913:979224393963893782:0:0.csv) | 0.303 | 7.9× / 7.8× | 0.303 | staged 29093/40186/21279/450000→29093/40186/21279/450000 · 152 ms bulk gate · 0 ms writer pending · PTO 0/1 · 3.6 ms mean down FIFO · focus reply +0.305 s; 10192/9509 session B fragments |
| [quiche-bbr2-phone-baseline-83](results/journey/quiche-bbr2-phone-baseline-83.trace) | open | — | 0.000–0.929 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-83-0-loss.csv) | 0.927 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.2 ms mean down FIFO |
| [quiche-bbr2-phone-baseline-83](results/journey/quiche-bbr2-phone-baseline-83.trace) | read | — | 0.955–5.230 | ok | 0.667 | [1.116 quinn/bbr](results/oracle/quinn-bbr-phone-read-83-0-loss-8038573013798460515:9185700725501078647:0:0.csv) | 1.691 | 6.4× / 3.8× | 1.151 | staged 0/0/0/0→29093/40186/21279/0 · 366 ms bulk gate · 1849 ms writer pending · PTO 0/1 · 0.3 ms mean down FIFO |
| [quiche-bbr2-phone-baseline-83](results/journey/quiche-bbr2-phone-baseline-83.trace) | resume | — | 23.847–28.134 | ok | 2.057 | [2.989 quinn/bbr](results/oracle/quinn-bbr-phone-resume-83-16384-loss-3121924630749268421:14935300577799618897:0:0.csv) | 3.382 | 2.1× / 1.4× | 2.948 | staged 29093/40186/21279/16384→29093/40186/21279/450000 · 2731 ms bulk gate · 929 ms writer pending · PTO 0/4 · 22.9 ms mean down FIFO |
| [quiche-bbr2-phone-baseline-83](results/journey/quiche-bbr2-phone-baseline-83.trace) | focus | — | 28.457–31.706 | ok | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-83-0-loss-18255727197077146775:4057857270261466894:0:0.csv) | 0.303 | 10.8× / 10.7× | 0.303 | staged 29093/40186/21279/450000→29093/40186/21279/450000 · 152 ms bulk gate · 0 ms writer pending · PTO 2/0 · 3.7 ms mean down FIFO · focus reply +0.305 s; 9546/9536 session B fragments |
| [quiche-bbr2-phone-baseline-181](results/journey/quiche-bbr2-phone-baseline-181.trace) | open | — | 0.000–0.929 | ok | 0.901 | [0.916 quinn/cubic](results/oracle/quinn-cubic-phone-open-181-0-loss.csv) | 0.927 | 1.0× / 1.0× | 0.916 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.2 ms mean down FIFO |
| [quiche-bbr2-phone-baseline-181](results/journey/quiche-bbr2-phone-baseline-181.trace) | read | — | 0.955–2.978 | ok | 0.667 | [1.079 quinn/bbr](results/oracle/quinn-bbr-phone-read-181-0-loss-1637006220955662703:9657214123239448002:0:0.csv) | 2.012 | 3.0× / 1.9× | 1.074 | staged 0/0/0/0→29093/40186/21279/0 · 707 ms bulk gate · 1045 ms writer pending · PTO 1/0 · 0.7 ms mean down FIFO |
| [quiche-bbr2-phone-baseline-181](results/journey/quiche-bbr2-phone-baseline-181.trace) | resume | — | 23.336–34.464 | ok | 1.661 | [2.313 quinn/bbr](results/oracle/quinn-bbr-phone-resume-181-114096-loss-6255425880185831149:5212796873971545576:0:0.csv) | 2.871 | 6.7× / 4.8× | 2.797 | staged 29093/40186/21279/114096→29093/40186/21279/450000 · 9232 ms bulk gate · 1117 ms writer pending · PTO 0/1 · 44.5 ms mean down FIFO |
| [quiche-bbr2-phone-baseline-181](results/journey/quiche-bbr2-phone-baseline-181.trace) | focus | — | 34.800–41.178 | ok | 0.301 | [0.303 quinn/cubic](results/oracle/quinn-cubic-phone-focus-181-0-loss-12461492687889482788:6736404621702491864:0:0.csv) | 0.303 | 21.2× / 21.0× | 0.303 | staged 29093/40186/21279/450000→29093/40186/21279/450000 · 198 ms bulk gate · 52 ms writer pending · PTO 0/4 · 1.5 ms mean down FIFO · focus reply +0.675 s; 11704/11684 session B fragments |
| [quinn-cubic-worse-baseline-29](results/journey/quinn-cubic-worse-baseline-29.trace) | open | yes | 0.000–4.000 | window_needs_retry | 1.383 | [4.400 quinn/cubic](results/oracle/quinn-cubic-worse-open-29-0-loss.csv) | 4.400 | ≥2.9× / ≥0.9× | 4.400 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/2 · 1.4 ms mean down FIFO |
| [quinn-cubic-worse-baseline-29](results/journey/quinn-cubic-worse-baseline-29.trace) | read | — | — | waiting_for_window_retry | — | — | — | — | — | no outstanding request for comparison |
| [quinn-cubic-worse-baseline-29](results/journey/quinn-cubic-worse-baseline-29.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quinn-cubic-worse-baseline-29](results/journey/quinn-cubic-worse-baseline-29.trace) | focus | — | 27.708–32.795 | ok | 0.463 | [0.465 quinn/cubic](results/oracle/quinn-cubic-worse-focus-29-0-loss-2122355286164773126:600987167647449777:0:0.csv) | 0.465 | 11.0× / 10.9× | 1.944 | staged 0/0/0/0→0/0/0/0 · 231 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.4 ms mean down FIFO · focus reply +0.497 s; 9454/9313 session B fragments |
| [quinn-cubic-worse-baseline-83](results/journey/quinn-cubic-worse-baseline-83.trace) | open | — | 0.000–3.309 | ok | 1.383 | [2.830 quiche/cubic](results/oracle/quiche-cubic-worse-open-83-0-loss.csv) | 4.745 | 2.4× / 1.2× | 2.830 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 1/1 · 0.9 ms mean down FIFO |
| [quinn-cubic-worse-baseline-83](results/journey/quinn-cubic-worse-baseline-83.trace) | read | yes | 4.268–8.900 | reading_needs_coverage | 1.271 | [2.207 quinn/bbr](results/oracle/quinn-bbr-worse-read-83-0-loss-3046110535403324364:17030434977737764502:0:0.csv) | 4.119 | ≥3.6× / ≥2.1× | 2.272 | staged 0/0/0/0→0/0/0/0 · 4397 ms bulk gate · 0 ms writer pending · PTO 1/0 · 8.9 ms mean down FIFO |
| [quinn-cubic-worse-baseline-83](results/journey/quinn-cubic-worse-baseline-83.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quinn-cubic-worse-baseline-83](results/journey/quinn-cubic-worse-baseline-83.trace) | focus | — | 26.883–34.883 | focus_window_needs_retry | 0.463 | [14.522 quinn/cubic](results/oracle/quinn-cubic-worse-focus-83-0-loss-5409804935804799846:766112293502744978:0:0.csv) | 14.522 | ≥17.3× / ≥0.6× | 0.465 | staged 0/0/0/0→0/0/0/0 · 3170 ms bulk gate · 0 ms writer pending · PTO 3/3 · 6.5 ms mean down FIFO · focus reply +3.991 s; 3072/10018 session B fragments |
| [quinn-cubic-worse-baseline-181](results/journey/quinn-cubic-worse-baseline-181.trace) | open | — | 0.000–1.402 | ok | 1.383 | [1.403 quinn/cubic](results/oracle/quinn-cubic-worse-open-181-0-loss.csv) | 1.403 | 1.0× / 1.0× | 1.403 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.9 ms mean down FIFO |
| [quinn-cubic-worse-baseline-181](results/journey/quinn-cubic-worse-baseline-181.trace) | read | yes | 1.435–8.900 | reading_needs_coverage | 1.271 | [3.125 quinn/cubic](results/oracle/quinn-cubic-worse-read-181-0-loss-2961401692847416390:15021662558423958087:0:0.csv) | 3.125 | ≥5.9× / ≥2.4× | 1.669 | staged 0/0/0/0→4096/8192/12288/0 · 6713 ms bulk gate · 0 ms writer pending · PTO 1/0 · 10.8 ms mean down FIFO |
| [quinn-cubic-worse-baseline-181](results/journey/quinn-cubic-worse-baseline-181.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quinn-cubic-worse-baseline-181](results/journey/quinn-cubic-worse-baseline-181.trace) | focus | — | 26.707–34.707 | focus_window_needs_retry | 0.463 | [5.727 quinn/cubic](results/oracle/quinn-cubic-worse-focus-181-0-loss-11844379086451900596:9731686967337938339:0:0.csv) | 5.727 | ≥17.3× / ≥1.4× | 0.465 | staged 12288/12288/16384/0→12288/12288/16384/0 · 231 ms bulk gate · 0 ms writer pending · PTO 3/4 · 2.0 ms mean down FIFO · focus reply +2.720 s; 4764/8979 session B fragments |
| [quinn-bbr-worse-baseline-29](results/journey/quinn-bbr-worse-baseline-29.trace) | open | yes | 0.000–4.000 | window_needs_retry | 1.383 | [4.400 quinn/cubic](results/oracle/quinn-cubic-worse-open-29-0-loss.csv) | 4.400 | ≥2.9× / ≥0.9× | 4.400 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/2 · 1.4 ms mean down FIFO |
| [quinn-bbr-worse-baseline-29](results/journey/quinn-bbr-worse-baseline-29.trace) | read | — | — | waiting_for_window_retry | — | — | — | — | — | no outstanding request for comparison |
| [quinn-bbr-worse-baseline-29](results/journey/quinn-bbr-worse-baseline-29.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quinn-bbr-worse-baseline-29](results/journey/quinn-bbr-worse-baseline-29.trace) | focus | — | 27.044–32.781 | ok | 0.463 | [0.465 quinn/cubic](results/oracle/quinn-cubic-worse-focus-29-0-loss-5567914239874154296:6938998755327787916:0:0.csv) | 0.465 | 12.4× / 12.3× | 1.944 | staged 0/0/0/0→0/0/0/0 · 231 ms bulk gate · 0 ms writer pending · PTO 0/1 · 3.1 ms mean down FIFO · focus reply +0.465 s; 9734/9092 session B fragments |
| [quinn-bbr-worse-baseline-83](results/journey/quinn-bbr-worse-baseline-83.trace) | open | — | 0.000–3.309 | ok | 1.383 | [2.830 quiche/cubic](results/oracle/quiche-cubic-worse-open-83-0-loss.csv) | 4.745 | 2.4× / 1.2× | 2.830 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 1/1 · 0.7 ms mean down FIFO |
| [quinn-bbr-worse-baseline-83](results/journey/quinn-bbr-worse-baseline-83.trace) | read | — | 3.853–6.087 | ok | 1.271 | [1.681 quinn/bbr](results/oracle/quinn-bbr-worse-read-83-0-loss-1374244607584810560:2764881927111083523:0:0.csv) | 1.681 | 1.8× / 1.3× | 2.272 | staged 0/0/0/0→29093/40186/21279/0 · 1605 ms bulk gate · 0 ms writer pending · PTO 1/0 · 30.8 ms mean down FIFO |
| [quinn-bbr-worse-baseline-83](results/journey/quinn-bbr-worse-baseline-83.trace) | resume | — | 25.510–35.544 | ok | 4.488 | [5.148 quinn/bbr](results/oracle/quinn-bbr-worse-resume-83-0-loss-5600204252785645263:17963345788572221298:0:0.csv) | 5.148 | 2.2× / 1.9× | 5.498 | staged 29093/40186/21279/0→29093/40186/21279/450000 · 8565 ms bulk gate · 0 ms writer pending · PTO 0/1 · 98.5 ms mean down FIFO |
| [quinn-bbr-worse-baseline-83](results/journey/quinn-bbr-worse-baseline-83.trace) | focus | yes | 37.156–45.156 | focus_window_needs_retry | 0.463 | [1.713 quinn/cubic](results/oracle/quinn-cubic-worse-focus-83-0-loss-9479578813857075700:7297792887240174587:0:0.csv) | 1.713 | ≥17.3× / ≥4.7× | 0.465 | staged 29093/40186/21279/450000→29093/40186/21279/450000 · 231 ms bulk gate · 0 ms writer pending · PTO 0/1 · 2.9 ms mean down FIFO · focus reply +0.465 s; 7722/12462 session B fragments |
| [quinn-bbr-worse-baseline-181](results/journey/quinn-bbr-worse-baseline-181.trace) | open | — | 0.000–1.402 | ok | 1.383 | [1.403 quinn/cubic](results/oracle/quinn-cubic-worse-open-181-0-loss.csv) | 1.403 | 1.0× / 1.0× | 1.403 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.7 ms mean down FIFO |
| [quinn-bbr-worse-baseline-181](results/journey/quinn-bbr-worse-baseline-181.trace) | read | — | 1.435–4.751 | ok | 1.271 | [6.457 quiche/bbr2](results/oracle/quiche-bbr2-worse-read-181-0-loss-10231353292619092731:15021662558423958087:1:0.csv) | 30.865 | 2.6× / 0.5× | 1.669 | staged 0/0/0/0→29093/40186/21279/0 · 1567 ms bulk gate · 0 ms writer pending · PTO 0/0 · 24.7 ms mean down FIFO |
| [quinn-bbr-worse-baseline-181](results/journey/quinn-bbr-worse-baseline-181.trace) | resume | — | 26.079–37.262 | ok | 4.488 | [5.636 quinn/cubic](results/oracle/quinn-cubic-worse-resume-181-0-loss-2249247152551738406:73341711416431819:0:1.csv) | 5.915 | 2.5× / 2.0× | 6.663 | staged 29093/40186/21279/0→29093/40186/21279/450000 · 9860 ms bulk gate · 0 ms writer pending · PTO 0/1 · 102.7 ms mean down FIFO |
| [quinn-bbr-worse-baseline-181](results/journey/quinn-bbr-worse-baseline-181.trace) | focus | yes | 38.298–46.298 | focus_window_needs_retry | 0.463 | [0.465 quinn/cubic](results/oracle/quinn-cubic-worse-focus-181-0-loss-5873883789808948430:2377128048760691526:0:0.csv) | 0.465 | ≥17.3× / ≥17.2× | 0.465 | staged 29093/40186/21279/450000→29093/40186/21279/450000 · 330 ms bulk gate · 0 ms writer pending · PTO 3/2 · 9.7 ms mean down FIFO · focus reply +4.753 s; 4338/12876 session B fragments |
| [quiche-cubic-worse-baseline-29](results/journey/quiche-cubic-worse-baseline-29.trace) | open | yes | 0.000–4.000 | window_needs_retry | 1.383 | [4.400 quinn/cubic](results/oracle/quinn-cubic-worse-open-29-0-loss.csv) | 4.421 | ≥2.9× / ≥0.9× | 4.400 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/2 · 0.8 ms mean down FIFO |
| [quiche-cubic-worse-baseline-29](results/journey/quiche-cubic-worse-baseline-29.trace) | read | — | — | waiting_for_window_retry | — | — | — | — | — | no outstanding request for comparison |
| [quiche-cubic-worse-baseline-29](results/journey/quiche-cubic-worse-baseline-29.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quiche-cubic-worse-baseline-29](results/journey/quiche-cubic-worse-baseline-29.trace) | focus | — | 34.769–42.769 | focus_window_needs_retry | 0.463 | [0.465 quinn/cubic](results/oracle/quinn-cubic-worse-focus-29-0-loss-4520433015258077800:17418576533252430171:0:0.csv) | 0.465 | ≥17.3× / ≥17.2× | 1.944 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 230 ms writer pending · PTO 8/19 · 3.2 ms mean down FIFO · focus reply +0.700 s; 2752/11667 session B fragments |
| [quiche-cubic-worse-baseline-83](results/journey/quiche-cubic-worse-baseline-83.trace) | open | yes | 0.000–4.000 | window_needs_retry | 1.383 | [2.830 quiche/cubic](results/oracle/quiche-cubic-worse-open-83-0-loss.csv) | 2.830 | ≥2.9× / ≥1.4× | 2.830 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/2 · 0.7 ms mean down FIFO |
| [quiche-cubic-worse-baseline-83](results/journey/quiche-cubic-worse-baseline-83.trace) | read | — | — | waiting_for_window_retry | — | — | — | — | — | no outstanding request for comparison |
| [quiche-cubic-worse-baseline-83](results/journey/quiche-cubic-worse-baseline-83.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quiche-cubic-worse-baseline-83](results/journey/quiche-cubic-worse-baseline-83.trace) | focus | — | 31.610–39.610 | focus_window_needs_retry | 0.463 | [0.465 quinn/cubic](results/oracle/quinn-cubic-worse-focus-83-0-loss-3639843880898908371:8874394764005188612:0:0.csv) | 0.465 | ≥17.3× / ≥17.2× | 0.465 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 231 ms writer pending · PTO 2/4 · 0.7 ms mean down FIFO · focus reply +0.476 s; 8606/10614 session B fragments |
| [quiche-cubic-worse-baseline-181](results/journey/quiche-cubic-worse-baseline-181.trace) | open | — | 0.000–1.423 | ok | 1.383 | [1.403 quinn/cubic](results/oracle/quinn-cubic-worse-open-181-0-loss.csv) | 1.424 | 1.0× / 1.0× | 1.403 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.6 ms mean down FIFO |
| [quiche-cubic-worse-baseline-181](results/journey/quiche-cubic-worse-baseline-181.trace) | read | yes | 1.450–8.900 | reading_needs_coverage | 1.271 | [2.511 quinn/bbr](results/oracle/quinn-bbr-worse-read-181-0-loss-12994792610777246018:16256412980967968321:0:0.csv) | — | ≥5.9× / ≥3.0× | 1.669 | staged 0/0/0/0→0/0/0/0 · 1969 ms bulk gate · 5248 ms writer pending · PTO 3/8 · 3.1 ms mean down FIFO |
| [quiche-cubic-worse-baseline-181](results/journey/quiche-cubic-worse-baseline-181.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quiche-cubic-worse-baseline-181](results/journey/quiche-cubic-worse-baseline-181.trace) | focus | — | 30.808–38.808 | focus_window_needs_retry | 0.463 | [0.465 quinn/cubic](results/oracle/quinn-cubic-worse-focus-181-0-loss-8147166325373299092:14475096248462914870:0:0.csv) | 0.465 | ≥17.3× / ≥17.2× | 0.465 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 230 ms writer pending · PTO 1/0 · 1.2 ms mean down FIFO · focus reply +0.484 s; 4574/10346 session B fragments |
| [quiche-bbr2-worse-baseline-29](results/journey/quiche-bbr2-worse-baseline-29.trace) | open | yes | 0.000–4.000 | window_needs_retry | 1.383 | [4.400 quinn/cubic](results/oracle/quinn-cubic-worse-open-29-0-loss.csv) | 4.454 | ≥2.9× / ≥0.9× | 4.400 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/2 · 1.1 ms mean down FIFO |
| [quiche-bbr2-worse-baseline-29](results/journey/quiche-bbr2-worse-baseline-29.trace) | read | — | — | waiting_for_window_retry | — | — | — | — | — | no outstanding request for comparison |
| [quiche-bbr2-worse-baseline-29](results/journey/quiche-bbr2-worse-baseline-29.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quiche-bbr2-worse-baseline-29](results/journey/quiche-bbr2-worse-baseline-29.trace) | focus | — | 28.988–36.988 | focus_window_needs_retry | 0.463 | [0.465 quinn/cubic](results/oracle/quinn-cubic-worse-focus-29-0-loss-3423584239526236169:6145019981071866433:0:0.csv) | 0.465 | ≥17.3× / ≥17.2× | 1.944 | staged 0/0/0/0→0/0/0/0 · 232 ms bulk gate · 0 ms writer pending · PTO 1/2 · 166.6 ms mean down FIFO · focus reply +0.675 s; 8676/9740 session B fragments |
| [quiche-bbr2-worse-baseline-83](results/journey/quiche-bbr2-worse-baseline-83.trace) | open | — | 0.000–3.875 | ok | 1.383 | [2.830 quiche/cubic](results/oracle/quiche-cubic-worse-open-83-0-loss.csv) | 2.863 | 2.8× / 1.4× | 2.830 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/3 · 0.1 ms mean down FIFO |
| [quiche-bbr2-worse-baseline-83](results/journey/quiche-bbr2-worse-baseline-83.trace) | read | yes | 3.875–8.900 | reading_needs_coverage | 1.271 | [1.904 quinn/bbr](results/oracle/quinn-bbr-worse-read-83-0-loss-5665222603852137978:9906860626857952265:0:0.csv) | 13.415 | ≥4.0× / ≥2.6× | 2.272 | staged 0/0/0/0→16384/16384/8192/0 · 3519 ms bulk gate · 1396 ms writer pending · PTO 4/4 · 2.6 ms mean down FIFO |
| [quiche-bbr2-worse-baseline-83](results/journey/quiche-bbr2-worse-baseline-83.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quiche-bbr2-worse-baseline-83](results/journey/quiche-bbr2-worse-baseline-83.trace) | focus | — | 28.023–36.023 | focus_window_needs_retry | 0.463 | [0.465 quinn/cubic](results/oracle/quinn-cubic-worse-focus-83-0-loss-4338500184855330852:1607346674547342765:0:0.csv) | 0.465 | ≥17.3× / ≥17.2× | 0.465 | staged 29093/40186/21279/0→29093/40186/21279/0 · 67 ms bulk gate · 164 ms writer pending · PTO 3/12 · 3.5 ms mean down FIFO · focus reply +0.570 s; 4434/9418 session B fragments |
| [quiche-bbr2-worse-baseline-181](results/journey/quiche-bbr2-worse-baseline-181.trace) | open | — | 0.000–1.427 | ok | 1.383 | [1.403 quinn/cubic](results/oracle/quinn-cubic-worse-open-181-0-loss.csv) | 1.424 | 1.0× / 1.0× | 1.403 | staged 0/0/0/0→0/0/0/0 · 0 ms bulk gate · 0 ms writer pending · PTO 0/0 · 0.3 ms mean down FIFO |
| [quiche-bbr2-worse-baseline-181](results/journey/quiche-bbr2-worse-baseline-181.trace) | read | yes | 1.457–8.900 | reading_needs_coverage | 1.271 | [2.185 quinn/bbr](results/oracle/quinn-bbr-worse-read-181-0-loss-8111647946190399898:16256412980967968321:0:0.csv) | 3.519 | ≥5.9× / ≥3.4× | 1.669 | staged 0/0/0/0→29093/40130/4096/0 · 5433 ms bulk gate · 2007 ms writer pending · PTO 1/0 · 0.8 ms mean down FIFO |
| [quiche-bbr2-worse-baseline-181](results/journey/quiche-bbr2-worse-baseline-181.trace) | resume | — | — | no_partial_page_to_resume | — | — | — | — | — | no outstanding request for comparison |
| [quiche-bbr2-worse-baseline-181](results/journey/quiche-bbr2-worse-baseline-181.trace) | focus | — | 30.428–37.468 | ok | 0.463 | [0.465 quinn/cubic](results/oracle/quinn-cubic-worse-focus-181-0-loss-12319097872452170235:3073060082288404259:0:0.csv) | 0.465 | 15.2× / 15.1× | 0.465 | staged 29093/40186/16291/0→29093/40186/16291/0 · 0 ms bulk gate · 231 ms writer pending · PTO 4/3 · 0.3 ms mean down FIFO · focus reply +0.496 s; 10238/10220 session B fragments |

## Full target scores by variant

OBSERVED — Each link has 12 journeys. Each of the four studied phases keeps the original threshold. Later dependent phases can move when an earlier phase succeeds or fails. Check individual rows and first misses before interpreting total scores.

| Variant | Link | Entire journey | Cold window | Three pages | Continuation | Focus B | First misses |
|---|---|---:|---:|---:|---:|---:|---|
| baseline | phone | 7/12 | 12 | 9 | 7 | 9 | resume-partial-page 2, none 7, read-three 3 |
| baseline | worse | 0/12 | 7 | 2 | 2 | 3 | open-window 5, read-three 5, focus-B-existing-stream 2 |
| no-loss | phone | 12/12 | 12 | 12 | 12 | 12 | none 12 |
| no-loss | worse | 12/12 | 12 | 12 | 12 | 12 | none 12 |
| small-preview | phone | 6/12 | 12 | 9 | 6 | 8 | resume-partial-page 3, none 6, read-three 3 |
| small-preview | worse | 0/12 | 7 | 2 | 2 | 3 | open-window 5, read-three 5, focus-B-existing-stream 2 |
| newest-first | phone | 7/12 | 12 | 9 | 7 | 7 | resume-partial-page 2, none 7, read-three 3 |
| newest-first | worse | 0/12 | 7 | 2 | 2 | 2 | open-window 5, read-three 5, focus-B-existing-stream 2 |
| first-window | phone | 7/12 | 12 | 8 | 7 | 8 | read-three 4, none 7, resume-partial-page 1 |
| first-window | worse | 0/12 | 8 | 2 | 1 | 0 | open-window 4, read-three 6, resume-partial-page 1, focus-B-existing-stream 1 |
| larger-flight | phone | 5/12 | 12 | 11 | 8 | 8 | none 5, resume-partial-page 3, focus-B-existing-stream 2, read-three 1, migrated-page-result 1 |
| larger-flight | worse | 0/12 | 7 | 3 | 3 | 3 | open-window 4, read-three 4, focus-B-existing-stream 3, adapter error 1 |
| held-window | phone | 6/12 | 12 | 9 | 7 | 7 | resume-partial-page 2, none 6, read-three 3, home-full-coverage 1 |
| held-window | worse | 0/12 | 8 | 2 | 2 | 2 | open-window 4, read-three 6, focus-B-existing-stream 2 |
| checked-focus | phone | 7/12 | 12 | 9 | 7 | 12 | resume-partial-page 2, none 7, read-three 3 |
| checked-focus | worse | 1/12 | 7 | 2 | 2 | 8 | open-window 5, read-three 5, none 1, focus-B-existing-stream 1 |
| no-waveform | phone | 8/12 | 12 | 12 | 9 | 9 | none 8, home-full-coverage 1, resume-partial-page 3 |
| no-waveform | worse | 0/12 | 6 | 2 | 1 | 4 | open-window 6, resume-partial-page 1, focus-B-existing-stream 1, read-three 4 |
| short-window | phone | 8/12 | 12 | 9 | 8 | 9 | none 8, resume-partial-page 1, read-three 3 |
| short-window | worse | 0/12 | 8 | 3 | 3 | 2 | open-window 4, read-three 5, focus-B-existing-stream 3 |
| quiet-resume | phone | 7/12 | 12 | 9 | 7 | 7 | resume-partial-page 2, none 7, read-three 3 |
| quiet-resume | worse | 0/12 | 7 | 2 | 2 | 3 | open-window 4, read-three 5, focus-B-existing-stream 2, adapter error 1 |
| renew-page | phone | 6/12 | 12 | 9 | 7 | 9 | resume-partial-page 2, none 6, read-three 3, home-full-coverage 1 |
| renew-page | worse | 0/12 | 7 | 3 | 2 | 3 | open-window 5, read-three 4, focus-B-existing-stream 2, resume-partial-page 1 |
| quiet-read | phone | 6/12 | 12 | 9 | 7 | 9 | none 6, resume-partial-page 2, read-three 3, migrated-page-result 1 |
| quiet-read | worse | 0/12 | 8 | 4 | 4 | 2 | open-window 4, read-three 4, focus-B-existing-stream 4 |

## Visible previews and all four phase results in each variant

OBSERVED — Byte-capped and newest-row readiness are independent of completing all three pages. Their times start from the three-page demand. The cached-window marker comes from a pre-seeded fixture preview, while the scored open and focus still wait for the real stream.

| Journey | First unmet original target | Open | First page preview / newest row, s | Three pages | Resume | Focus B |
|---|---|---:|---|---:|---:|---:|
| [quinn-cubic-phone-baseline-29](results/journey/quinn-cubic-phone-baseline-29.csv) | resume-partial-page | 0.915 | 0.669 / 3.494 | 4.119 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-baseline-83](results/journey/quinn-cubic-phone-baseline-83.csv) | resume-partial-page | 0.915 | 0.952 / 4.265 | 4.577 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-baseline-181](results/journey/quinn-cubic-phone-baseline-181.csv) | none | 0.915 | 0.909 / 3.420 | 4.040 | 18.191 | 4.901 |
| [quinn-bbr-phone-baseline-29](results/journey/quinn-bbr-phone-baseline-29.csv) | none | 0.915 | 0.352 / 1.280 | 1.377 | 1.970 | 2.510 |
| [quinn-bbr-phone-baseline-83](results/journey/quinn-bbr-phone-baseline-83.csv) | none | 0.915 | 0.352 / 1.090 | 1.624 | 3.797 | 2.791 |
| [quinn-bbr-phone-baseline-181](results/journey/quinn-bbr-phone-baseline-181.csv) | none | 0.915 | 0.352 / 0.994 | 1.047 | 4.696 | 4.442 |
| [quiche-cubic-phone-baseline-29](results/journey/quiche-cubic-phone-baseline-29.csv) | read-three | 0.926 | 3.531 / — | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-baseline-83](results/journey/quiche-cubic-phone-baseline-83.csv) | read-three | 0.926 | 1.506 / — | ≥7.951 | ≥0.000 | 5.255 |
| [quiche-cubic-phone-baseline-181](results/journey/quiche-cubic-phone-baseline-181.csv) | read-three | 0.926 | 0.938 / — | ≥7.951 | ≥0.000 | 5.981 |
| [quiche-bbr2-phone-baseline-29](results/journey/quiche-bbr2-phone-baseline-29.csv) | none | 0.929 | 0.753 / 1.579 | 1.930 | 4.248 | 2.368 |
| [quiche-bbr2-phone-baseline-83](results/journey/quiche-bbr2-phone-baseline-83.csv) | none | 0.929 | 0.482 / 4.243 | 4.275 | 4.287 | 3.249 |
| [quiche-bbr2-phone-baseline-181](results/journey/quiche-bbr2-phone-baseline-181.csv) | none | 0.929 | 0.850 / 1.756 | 2.023 | 11.128 | 6.378 |
| [quinn-cubic-worse-baseline-29](results/journey/quinn-cubic-worse-baseline-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.087 |
| [quinn-cubic-worse-baseline-83](results/journey/quinn-cubic-worse-baseline-83.csv) | read-three | 3.309 | — / — | ≥4.632 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-baseline-181](results/journey/quinn-cubic-worse-baseline-181.csv) | read-three | 1.402 | 4.988 / — | ≥7.465 | ≥0.000 | ≥8.000 |
| [quinn-bbr-worse-baseline-29](results/journey/quinn-bbr-worse-baseline-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.737 |
| [quinn-bbr-worse-baseline-83](results/journey/quinn-bbr-worse-baseline-83.csv) | focus-B-existing-stream | 3.309 | 1.087 / 1.567 | 2.234 | 10.034 | ≥8.000 |
| [quinn-bbr-worse-baseline-181](results/journey/quinn-bbr-worse-baseline-181.csv) | focus-B-existing-stream | 1.402 | 1.645 / 2.741 | 3.316 | 11.183 | ≥8.000 |
| [quiche-cubic-worse-baseline-29](results/journey/quiche-cubic-worse-baseline-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-baseline-83](results/journey/quiche-cubic-worse-baseline-83.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-baseline-181](results/journey/quiche-cubic-worse-baseline-181.csv) | read-three | 1.423 | — / — | ≥7.450 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-baseline-29](results/journey/quiche-bbr2-worse-baseline-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-baseline-83](results/journey/quiche-bbr2-worse-baseline-83.csv) | read-three | 3.875 | 0.601 / — | ≥5.025 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-baseline-181](results/journey/quiche-bbr2-worse-baseline-181.csv) | read-three | 1.427 | 1.105 / 7.395 | ≥7.443 | ≥0.000 | 7.040 |
| [quinn-cubic-phone-no-loss-29](results/journey/quinn-cubic-phone-no-loss-29.csv) | none | 0.915 | 0.444 / 1.009 | 1.067 | 2.821 | 1.721 |
| [quinn-cubic-phone-no-loss-83](results/journey/quinn-cubic-phone-no-loss-83.csv) | none | 0.915 | 0.444 / 1.009 | 1.067 | 2.821 | 1.721 |
| [quinn-cubic-phone-no-loss-181](results/journey/quinn-cubic-phone-no-loss-181.csv) | none | 0.915 | 0.444 / 1.009 | 1.067 | 2.821 | 1.721 |
| [quinn-bbr-phone-no-loss-29](results/journey/quinn-bbr-phone-no-loss-29.csv) | none | 0.915 | 0.352 / 0.994 | 1.047 | 1.090 | 1.847 |
| [quinn-bbr-phone-no-loss-83](results/journey/quinn-bbr-phone-no-loss-83.csv) | none | 0.915 | 0.352 / 0.994 | 1.047 | 1.090 | 1.847 |
| [quinn-bbr-phone-no-loss-181](results/journey/quinn-bbr-phone-no-loss-181.csv) | none | 0.915 | 0.352 / 0.994 | 1.047 | 1.090 | 1.847 |
| [quiche-cubic-phone-no-loss-29](results/journey/quiche-cubic-phone-no-loss-29.csv) | none | 0.926 | 0.343 / 0.741 | 1.095 | 2.841 | 1.729 |
| [quiche-cubic-phone-no-loss-83](results/journey/quiche-cubic-phone-no-loss-83.csv) | none | 0.926 | 0.343 / 0.741 | 1.095 | 2.841 | 1.729 |
| [quiche-cubic-phone-no-loss-181](results/journey/quiche-cubic-phone-no-loss-181.csv) | none | 0.926 | 0.343 / 0.741 | 1.095 | 2.841 | 1.729 |
| [quiche-bbr2-phone-no-loss-29](results/journey/quiche-bbr2-phone-no-loss-29.csv) | none | 0.929 | 0.487 / 1.423 | 1.634 | 2.915 | 1.760 |
| [quiche-bbr2-phone-no-loss-83](results/journey/quiche-bbr2-phone-no-loss-83.csv) | none | 0.929 | 0.487 / 1.378 | 1.633 | 2.915 | 1.760 |
| [quiche-bbr2-phone-no-loss-181](results/journey/quiche-bbr2-phone-no-loss-181.csv) | none | 0.929 | 0.487 / 1.231 | 1.633 | 2.915 | 1.760 |
| [quinn-cubic-worse-no-loss-29](results/journey/quinn-cubic-worse-no-loss-29.csv) | none | 1.402 | 0.598 / 1.542 | 1.658 | 15.189 | 5.269 |
| [quinn-cubic-worse-no-loss-83](results/journey/quinn-cubic-worse-no-loss-83.csv) | none | 1.402 | 0.598 / 1.542 | 1.658 | 15.189 | 5.269 |
| [quinn-cubic-worse-no-loss-181](results/journey/quinn-cubic-worse-no-loss-181.csv) | none | 1.402 | 0.598 / 1.542 | 1.658 | 15.189 | 5.269 |
| [quinn-bbr-worse-no-loss-29](results/journey/quinn-bbr-worse-no-loss-29.csv) | none | 1.402 | 0.564 / 1.244 | 1.406 | 5.421 | 3.871 |
| [quinn-bbr-worse-no-loss-83](results/journey/quinn-bbr-worse-no-loss-83.csv) | none | 1.402 | 0.564 / 1.244 | 1.406 | 5.421 | 3.871 |
| [quinn-bbr-worse-no-loss-181](results/journey/quinn-bbr-worse-no-loss-181.csv) | none | 1.402 | 0.564 / 1.244 | 1.406 | 5.421 | 3.871 |
| [quiche-cubic-worse-no-loss-29](results/journey/quiche-cubic-worse-no-loss-29.csv) | none | 1.423 | 0.519 / 1.205 | 1.749 | 9.580 | 7.859 |
| [quiche-cubic-worse-no-loss-83](results/journey/quiche-cubic-worse-no-loss-83.csv) | none | 1.423 | 0.519 / 1.205 | 1.749 | 10.456 | 7.184 |
| [quiche-cubic-worse-no-loss-181](results/journey/quiche-cubic-worse-no-loss-181.csv) | none | 1.423 | 0.519 / 1.207 | 1.749 | 10.079 | 7.814 |
| [quiche-bbr2-worse-no-loss-29](results/journey/quiche-bbr2-worse-no-loss-29.csv) | none | 1.427 | 0.678 / 1.991 | 2.593 | 5.352 | 3.289 |
| [quiche-bbr2-worse-no-loss-83](results/journey/quiche-bbr2-worse-no-loss-83.csv) | none | 1.427 | 0.678 / 1.992 | 2.586 | 5.380 | 3.529 |
| [quiche-bbr2-worse-no-loss-181](results/journey/quiche-bbr2-worse-no-loss-181.csv) | none | 1.427 | 0.678 / 2.097 | 2.582 | 5.384 | 3.538 |
| [quinn-cubic-phone-small-preview-29](results/journey/quinn-cubic-phone-small-preview-29.csv) | resume-partial-page | 0.915 | 0.620 / 3.494 | 4.120 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-small-preview-83](results/journey/quinn-cubic-phone-small-preview-83.csv) | resume-partial-page | 0.915 | 0.626 / 4.265 | 4.577 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-small-preview-181](results/journey/quinn-cubic-phone-small-preview-181.csv) | resume-partial-page | 0.915 | 0.789 / 3.420 | 4.040 | ≥22.000 | ≥8.000 |
| [quinn-bbr-phone-small-preview-29](results/journey/quinn-bbr-phone-small-preview-29.csv) | none | 0.915 | 0.340 / 1.295 | 1.382 | 3.221 | 3.686 |
| [quinn-bbr-phone-small-preview-83](results/journey/quinn-bbr-phone-small-preview-83.csv) | none | 0.915 | 0.340 / 1.090 | 1.624 | 4.532 | 2.255 |
| [quinn-bbr-phone-small-preview-181](results/journey/quinn-bbr-phone-small-preview-181.csv) | none | 0.915 | 0.340 / 0.999 | 1.046 | 3.765 | 2.530 |
| [quiche-cubic-phone-small-preview-29](results/journey/quiche-cubic-phone-small-preview-29.csv) | read-three | 0.926 | 3.569 / — | ≥7.951 | ≥0.000 | 6.095 |
| [quiche-cubic-phone-small-preview-83](results/journey/quiche-cubic-phone-small-preview-83.csv) | read-three | 0.926 | 0.790 / — | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-small-preview-181](results/journey/quiche-cubic-phone-small-preview-181.csv) | read-three | 0.926 | 0.935 / 7.941 | ≥7.951 | ≥0.000 | 5.739 |
| [quiche-bbr2-phone-small-preview-29](results/journey/quiche-bbr2-phone-small-preview-29.csv) | none | 0.929 | 0.717 / 1.575 | 2.066 | 3.666 | 3.288 |
| [quiche-bbr2-phone-small-preview-83](results/journey/quiche-bbr2-phone-small-preview-83.csv) | none | 0.929 | 0.471 / 2.005 | 2.056 | 2.905 | 3.239 |
| [quiche-bbr2-phone-small-preview-181](results/journey/quiche-bbr2-phone-small-preview-181.csv) | none | 0.929 | 0.855 / 1.759 | 2.012 | 2.281 | 3.682 |
| [quinn-cubic-worse-small-preview-29](results/journey/quinn-cubic-worse-small-preview-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.087 |
| [quinn-cubic-worse-small-preview-83](results/journey/quinn-cubic-worse-small-preview-83.csv) | read-three | 3.309 | — / — | ≥4.632 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-small-preview-181](results/journey/quinn-cubic-worse-small-preview-181.csv) | read-three | 1.402 | 4.558 / — | ≥7.465 | ≥0.000 | ≥8.000 |
| [quinn-bbr-worse-small-preview-29](results/journey/quinn-bbr-worse-small-preview-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.737 |
| [quinn-bbr-worse-small-preview-83](results/journey/quinn-bbr-worse-small-preview-83.csv) | focus-B-existing-stream | 3.309 | 1.087 / 1.719 | 2.684 | 9.808 | ≥8.000 |
| [quinn-bbr-worse-small-preview-181](results/journey/quinn-bbr-worse-small-preview-181.csv) | focus-B-existing-stream | 1.402 | 1.611 / 2.194 | 2.986 | 10.263 | ≥8.000 |
| [quiche-cubic-worse-small-preview-29](results/journey/quiche-cubic-worse-small-preview-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-small-preview-83](results/journey/quiche-cubic-worse-small-preview-83.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-small-preview-181](results/journey/quiche-cubic-worse-small-preview-181.csv) | read-three | 1.423 | — / — | ≥7.450 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-small-preview-29](results/journey/quiche-bbr2-worse-small-preview-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 6.322 |
| [quiche-bbr2-worse-small-preview-83](results/journey/quiche-bbr2-worse-small-preview-83.csv) | read-three | 3.875 | 0.561 / 4.070 | ≥5.025 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-small-preview-181](results/journey/quiche-bbr2-worse-small-preview-181.csv) | read-three | 1.427 | 1.099 / 5.810 | ≥7.443 | ≥0.000 | ≥8.000 |
| [quinn-cubic-phone-newest-first-29](results/journey/quinn-cubic-phone-newest-first-29.csv) | resume-partial-page | 0.915 | 0.669 / 0.669 | 4.119 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-newest-first-83](results/journey/quinn-cubic-phone-newest-first-83.csv) | resume-partial-page | 0.915 | 0.952 / 0.952 | 4.577 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-newest-first-181](results/journey/quinn-cubic-phone-newest-first-181.csv) | none | 0.915 | 0.909 / 0.909 | 4.040 | 18.191 | 4.901 |
| [quinn-bbr-phone-newest-first-29](results/journey/quinn-bbr-phone-newest-first-29.csv) | none | 0.915 | 0.352 / 0.352 | 1.377 | 1.970 | 2.510 |
| [quinn-bbr-phone-newest-first-83](results/journey/quinn-bbr-phone-newest-first-83.csv) | none | 0.915 | 0.352 / 0.352 | 1.624 | 3.797 | 2.791 |
| [quinn-bbr-phone-newest-first-181](results/journey/quinn-bbr-phone-newest-first-181.csv) | none | 0.915 | 0.352 / 0.352 | 1.047 | 4.696 | 4.442 |
| [quiche-cubic-phone-newest-first-29](results/journey/quiche-cubic-phone-newest-first-29.csv) | read-three | 0.926 | 4.547 / 4.547 | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-newest-first-83](results/journey/quiche-cubic-phone-newest-first-83.csv) | read-three | 0.926 | 0.808 / 0.808 | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-newest-first-181](results/journey/quiche-cubic-phone-newest-first-181.csv) | read-three | 0.926 | 0.938 / 0.938 | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-phone-newest-first-29](results/journey/quiche-bbr2-phone-newest-first-29.csv) | none | 0.929 | 0.753 / 0.753 | 1.829 | 3.842 | 3.381 |
| [quiche-bbr2-phone-newest-first-83](results/journey/quiche-bbr2-phone-newest-first-83.csv) | none | 0.929 | 0.482 / 0.482 | 2.138 | 9.197 | 6.686 |
| [quiche-bbr2-phone-newest-first-181](results/journey/quiche-bbr2-phone-newest-first-181.csv) | none | 0.929 | 0.850 / 0.850 | 1.928 | 5.196 | 4.161 |
| [quinn-cubic-worse-newest-first-29](results/journey/quinn-cubic-worse-newest-first-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.087 |
| [quinn-cubic-worse-newest-first-83](results/journey/quinn-cubic-worse-newest-first-83.csv) | read-three | 3.309 | — / — | ≥4.632 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-newest-first-181](results/journey/quinn-cubic-worse-newest-first-181.csv) | read-three | 1.402 | 4.988 / 4.988 | ≥7.465 | ≥0.000 | ≥8.000 |
| [quinn-bbr-worse-newest-first-29](results/journey/quinn-bbr-worse-newest-first-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.737 |
| [quinn-bbr-worse-newest-first-83](results/journey/quinn-bbr-worse-newest-first-83.csv) | focus-B-existing-stream | 3.309 | 1.087 / 1.087 | 2.234 | 10.034 | ≥8.000 |
| [quinn-bbr-worse-newest-first-181](results/journey/quinn-bbr-worse-newest-first-181.csv) | focus-B-existing-stream | 1.402 | 1.645 / 1.645 | 3.316 | 11.183 | ≥8.000 |
| [quiche-cubic-worse-newest-first-29](results/journey/quiche-cubic-worse-newest-first-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-newest-first-83](results/journey/quiche-cubic-worse-newest-first-83.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-newest-first-181](results/journey/quiche-cubic-worse-newest-first-181.csv) | read-three | 1.423 | — / — | ≥7.450 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-newest-first-29](results/journey/quiche-bbr2-worse-newest-first-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-newest-first-83](results/journey/quiche-bbr2-worse-newest-first-83.csv) | read-three | 3.875 | 0.601 / 0.601 | ≥5.025 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-newest-first-181](results/journey/quiche-bbr2-worse-newest-first-181.csv) | read-three | 1.427 | 3.043 / 3.043 | ≥7.443 | ≥0.000 | ≥8.000 |
| [quinn-cubic-phone-first-window-29](results/journey/quinn-cubic-phone-first-window-29.csv) | read-three | 0.915 | 1.552 / 6.933 | ≥7.963 | ≥0.000 | ≥8.000 |
| [quinn-cubic-phone-first-window-83](results/journey/quinn-cubic-phone-first-window-83.csv) | none | 0.915 | 2.770 / 5.661 | 6.290 | 21.921 | 7.184 |
| [quinn-cubic-phone-first-window-181](results/journey/quinn-cubic-phone-first-window-181.csv) | resume-partial-page | 0.915 | 1.230 / 4.090 | 4.627 | ≥22.000 | ≥8.000 |
| [quinn-bbr-phone-first-window-29](results/journey/quinn-bbr-phone-first-window-29.csv) | none | 0.915 | 0.381 / 1.105 | 1.419 | 4.140 | 3.672 |
| [quinn-bbr-phone-first-window-83](results/journey/quinn-bbr-phone-first-window-83.csv) | none | 0.915 | 0.381 / 0.866 | 1.813 | 4.005 | 3.277 |
| [quinn-bbr-phone-first-window-181](results/journey/quinn-bbr-phone-first-window-181.csv) | none | 0.915 | 0.381 / 0.771 | 1.273 | 3.546 | 3.816 |
| [quiche-cubic-phone-first-window-29](results/journey/quiche-cubic-phone-first-window-29.csv) | read-three | 0.926 | 0.988 / 7.537 | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-first-window-83](results/journey/quiche-cubic-phone-first-window-83.csv) | read-three | 0.926 | 1.247 / 5.939 | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-first-window-181](results/journey/quiche-cubic-phone-first-window-181.csv) | read-three | 0.926 | 0.815 / 5.665 | ≥7.951 | ≥0.000 | 5.974 |
| [quiche-bbr2-phone-first-window-29](results/journey/quiche-bbr2-phone-first-window-29.csv) | none | 0.929 | 1.086 / 1.328 | 1.979 | 1.831 | 3.345 |
| [quiche-bbr2-phone-first-window-83](results/journey/quiche-bbr2-phone-first-window-83.csv) | none | 0.929 | 0.657 / 1.591 | 2.150 | 3.725 | 3.264 |
| [quiche-bbr2-phone-first-window-181](results/journey/quiche-bbr2-phone-first-window-181.csv) | none | 0.929 | 0.463 / 1.517 | 2.071 | 4.643 | 3.594 |
| [quinn-cubic-worse-first-window-29](results/journey/quinn-cubic-worse-first-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-first-window-83](results/journey/quinn-cubic-worse-first-window-83.csv) | read-three | 3.309 | 4.505 / — | ≥4.807 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-first-window-181](results/journey/quinn-cubic-worse-first-window-181.csv) | read-three | 1.402 | 2.144 / — | ≥7.466 | — | — |
| [quinn-bbr-worse-first-window-29](results/journey/quinn-bbr-worse-first-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quinn-bbr-worse-first-window-83](results/journey/quinn-bbr-worse-first-window-83.csv) | resume-partial-page | 3.309 | 1.136 / 1.328 | 3.756 | ≥22.000 | ≥8.000 |
| [quinn-bbr-worse-first-window-181](results/journey/quinn-bbr-worse-first-window-181.csv) | focus-B-existing-stream | 1.402 | 0.982 / 2.204 | 3.139 | 9.454 | ≥8.000 |
| [quiche-cubic-worse-first-window-29](results/journey/quiche-cubic-worse-first-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-first-window-83](results/journey/quiche-cubic-worse-first-window-83.csv) | read-three | 3.303 | — / — | ≥5.591 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-first-window-181](results/journey/quiche-cubic-worse-first-window-181.csv) | read-three | 1.423 | — / — | ≥7.450 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-first-window-29](results/journey/quiche-bbr2-worse-first-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-first-window-83](results/journey/quiche-bbr2-worse-first-window-83.csv) | read-three | 3.342 | 0.546 / 4.994 | ≥5.558 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-first-window-181](results/journey/quiche-bbr2-worse-first-window-181.csv) | read-three | 1.427 | 0.634 / 4.671 | ≥7.443 | ≥0.000 | ≥8.000 |
| [quinn-cubic-phone-larger-flight-29](results/journey/quinn-cubic-phone-larger-flight-29.csv) | none | 0.915 | 0.352 / 2.259 | 2.259 | 15.327 | 5.140 |
| [quinn-cubic-phone-larger-flight-83](results/journey/quinn-cubic-phone-larger-flight-83.csv) | resume-partial-page | 0.915 | 0.352 / 2.239 | 2.529 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-larger-flight-181](results/journey/quinn-cubic-phone-larger-flight-181.csv) | resume-partial-page | 0.915 | 0.444 / 1.599 | 1.865 | ≥22.000 | 6.140 |
| [quinn-bbr-phone-larger-flight-29](results/journey/quinn-bbr-phone-larger-flight-29.csv) | none | 0.915 | 0.352 / 1.348 | 1.348 | 4.065 | 2.527 |
| [quinn-bbr-phone-larger-flight-83](results/journey/quinn-bbr-phone-larger-flight-83.csv) | none | 0.915 | 0.352 / 1.081 | 1.659 | 3.239 | 2.366 |
| [quinn-bbr-phone-larger-flight-181](results/journey/quinn-bbr-phone-larger-flight-181.csv) | none | 0.915 | 0.352 / 1.073 | 1.111 | 4.106 | 3.144 |
| [quiche-cubic-phone-larger-flight-29](results/journey/quiche-cubic-phone-larger-flight-29.csv) | focus-B-existing-stream | 0.926 | 0.679 / 1.904 | 3.654 | 21.771 | ≥8.000 |
| [quiche-cubic-phone-larger-flight-83](results/journey/quiche-cubic-phone-larger-flight-83.csv) | resume-partial-page | 0.926 | 0.337 / 2.695 | 5.052 | ≥22.000 | ≥8.000 |
| [quiche-cubic-phone-larger-flight-181](results/journey/quiche-cubic-phone-larger-flight-181.csv) | read-three | 0.926 | 0.346 / 3.833 | ≥7.951 | ≥0.000 | 3.585 |
| [quiche-bbr2-phone-larger-flight-29](results/journey/quiche-bbr2-phone-larger-flight-29.csv) | focus-B-existing-stream | 0.927 | 0.743 / 1.782 | 1.801 | 17.793 | ≥8.000 |
| [quiche-bbr2-phone-larger-flight-83](results/journey/quiche-bbr2-phone-larger-flight-83.csv) | none | 0.927 | 0.431 / 1.260 | 1.833 | 8.757 | 6.508 |
| [quiche-bbr2-phone-larger-flight-181](results/journey/quiche-bbr2-phone-larger-flight-181.csv) | migrated-page-result | 0.927 | 0.431 / 1.140 | 1.495 | 3.103 | 4.190 |
| [quinn-cubic-worse-larger-flight-29](results/journey/quinn-cubic-worse-larger-flight-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.568 |
| [quinn-cubic-worse-larger-flight-83](results/journey/quinn-cubic-worse-larger-flight-83.csv) | read-three | 3.309 | 1.537 / — | ≥4.960 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-larger-flight-181](results/journey/quinn-cubic-worse-larger-flight-181.csv) | read-three | 1.402 | — / — | ≥7.465 | ≥0.000 | ≥8.000 |
| [quinn-bbr-worse-larger-flight-29](results/journey/quinn-bbr-worse-larger-flight-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.815 |
| [quinn-bbr-worse-larger-flight-83](results/journey/quinn-bbr-worse-larger-flight-83.csv) | focus-B-existing-stream | 3.309 | 1.076 / 1.693 | 2.323 | 9.546 | ≥8.000 |
| [quinn-bbr-worse-larger-flight-181](results/journey/quinn-bbr-worse-larger-flight-181.csv) | focus-B-existing-stream | 1.402 | 1.713 / 2.516 | 3.692 | 10.336 | ≥8.000 |
| [quiche-cubic-worse-larger-flight-29](results/journey/quiche-cubic-worse-larger-flight-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-larger-flight-83](results/journey/quiche-cubic-worse-larger-flight-83.csv) | read-three | 3.297 | — / — | ≥5.602 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-larger-flight-181](results/journey/quiche-cubic-worse-larger-flight-181.csv) | read-three | 1.423 | 2.119 / — | ≥7.450 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-larger-flight-29](results/journey/quiche-bbr2-worse-larger-flight-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 7.385 |
| [quiche-bbr2-worse-larger-flight-83](results/journey/quiche-bbr2-worse-larger-flight-83.err) | open-window | — | — | — | — | — |
| [quiche-bbr2-worse-larger-flight-181](results/journey/quiche-bbr2-worse-larger-flight-181.csv) | focus-B-existing-stream | 1.424 | 1.611 / 2.324 | 2.859 | 9.710 | ≥8.000 |
| [quinn-cubic-phone-held-window-29](results/journey/quinn-cubic-phone-held-window-29.csv) | resume-partial-page | 0.915 | 0.669 / 3.494 | 4.119 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-held-window-83](results/journey/quinn-cubic-phone-held-window-83.csv) | resume-partial-page | 0.915 | 0.952 / 4.265 | 4.577 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-held-window-181](results/journey/quinn-cubic-phone-held-window-181.csv) | none | 0.915 | 0.909 / 3.420 | 4.040 | 18.191 | 4.901 |
| [quinn-bbr-phone-held-window-29](results/journey/quinn-bbr-phone-held-window-29.csv) | none | 0.915 | 0.352 / 1.280 | 1.377 | 1.970 | 2.510 |
| [quinn-bbr-phone-held-window-83](results/journey/quinn-bbr-phone-held-window-83.csv) | none | 0.915 | 0.352 / 1.090 | 1.624 | 3.797 | 2.791 |
| [quinn-bbr-phone-held-window-181](results/journey/quinn-bbr-phone-held-window-181.csv) | none | 0.915 | 0.352 / 0.994 | 1.047 | 4.696 | 4.442 |
| [quiche-cubic-phone-held-window-29](results/journey/quiche-cubic-phone-held-window-29.csv) | read-three | 0.926 | 2.731 / — | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-held-window-83](results/journey/quiche-cubic-phone-held-window-83.csv) | read-three | 0.926 | 0.808 / — | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-held-window-181](results/journey/quiche-cubic-phone-held-window-181.csv) | read-three | 0.926 | 0.938 / 7.934 | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-phone-held-window-29](results/journey/quiche-bbr2-phone-held-window-29.csv) | none | 0.929 | 0.753 / 1.576 | 1.810 | 11.383 | 5.115 |
| [quiche-bbr2-phone-held-window-83](results/journey/quiche-bbr2-phone-held-window-83.csv) | none | 0.929 | 0.482 / 1.697 | 2.167 | 3.328 | 5.779 |
| [quiche-bbr2-phone-held-window-181](results/journey/quiche-bbr2-phone-held-window-181.csv) | home-full-coverage | 0.929 | 0.850 / 1.691 | 2.418 | 3.656 | 2.576 |
| [quinn-cubic-worse-held-window-29](results/journey/quinn-cubic-worse-held-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.087 |
| [quinn-cubic-worse-held-window-83](results/journey/quinn-cubic-worse-held-window-83.csv) | read-three | 3.309 | — / — | ≥4.632 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-held-window-181](results/journey/quinn-cubic-worse-held-window-181.csv) | read-three | 1.402 | 4.988 / — | ≥7.465 | ≥0.000 | ≥8.000 |
| [quinn-bbr-worse-held-window-29](results/journey/quinn-bbr-worse-held-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.737 |
| [quinn-bbr-worse-held-window-83](results/journey/quinn-bbr-worse-held-window-83.csv) | focus-B-existing-stream | 3.309 | 1.087 / 1.567 | 2.234 | 10.034 | ≥8.000 |
| [quinn-bbr-worse-held-window-181](results/journey/quinn-bbr-worse-held-window-181.csv) | focus-B-existing-stream | 1.402 | 1.645 / 2.741 | 3.316 | 11.183 | ≥8.000 |
| [quiche-cubic-worse-held-window-29](results/journey/quiche-cubic-worse-held-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-held-window-83](results/journey/quiche-cubic-worse-held-window-83.csv) | read-three | 3.781 | 0.992 / — | ≥5.118 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-held-window-181](results/journey/quiche-cubic-worse-held-window-181.csv) | read-three | 1.423 | — / — | ≥7.450 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-held-window-29](results/journey/quiche-bbr2-worse-held-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-held-window-83](results/journey/quiche-bbr2-worse-held-window-83.csv) | read-three | 3.875 | 0.601 / 4.812 | ≥5.025 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-held-window-181](results/journey/quiche-bbr2-worse-held-window-181.csv) | read-three | 1.427 | 1.105 / 5.746 | ≥7.443 | ≥0.000 | ≥8.000 |
| [quinn-cubic-phone-checked-focus-29](results/journey/quinn-cubic-phone-checked-focus-29.csv) | resume-partial-page | 0.915 | 0.669 / 3.494 | 4.119 | ≥22.000 | 2.091 |
| [quinn-cubic-phone-checked-focus-83](results/journey/quinn-cubic-phone-checked-focus-83.csv) | resume-partial-page | 0.915 | 0.952 / 4.265 | 4.577 | ≥22.000 | 1.666 |
| [quinn-cubic-phone-checked-focus-181](results/journey/quinn-cubic-phone-checked-focus-181.csv) | none | 0.915 | 0.909 / 3.420 | 4.040 | 18.191 | 1.066 |
| [quinn-bbr-phone-checked-focus-29](results/journey/quinn-bbr-phone-checked-focus-29.csv) | none | 0.915 | 0.352 / 1.280 | 1.377 | 1.970 | 0.835 |
| [quinn-bbr-phone-checked-focus-83](results/journey/quinn-bbr-phone-checked-focus-83.csv) | none | 0.915 | 0.352 / 1.090 | 1.624 | 3.797 | 0.713 |
| [quinn-bbr-phone-checked-focus-181](results/journey/quinn-bbr-phone-checked-focus-181.csv) | none | 0.915 | 0.352 / 0.994 | 1.047 | 4.696 | 0.453 |
| [quiche-cubic-phone-checked-focus-29](results/journey/quiche-cubic-phone-checked-focus-29.csv) | read-three | 0.926 | 2.730 / — | ≥7.951 | ≥0.000 | 0.327 |
| [quiche-cubic-phone-checked-focus-83](results/journey/quiche-cubic-phone-checked-focus-83.csv) | read-three | 0.926 | 0.808 / — | ≥7.951 | ≥0.000 | 1.426 |
| [quiche-cubic-phone-checked-focus-181](results/journey/quiche-cubic-phone-checked-focus-181.csv) | read-three | 0.926 | 0.938 / 7.631 | ≥7.951 | ≥0.000 | 0.891 |
| [quiche-bbr2-phone-checked-focus-29](results/journey/quiche-bbr2-phone-checked-focus-29.csv) | none | 0.929 | 0.753 / 1.577 | 1.808 | 4.098 | 0.615 |
| [quiche-bbr2-phone-checked-focus-83](results/journey/quiche-bbr2-phone-checked-focus-83.csv) | none | 0.929 | 0.482 / 1.681 | 1.997 | 3.727 | 0.431 |
| [quiche-bbr2-phone-checked-focus-181](results/journey/quiche-bbr2-phone-checked-focus-181.csv) | none | 0.929 | 0.850 / 1.683 | 1.767 | 3.431 | 1.102 |
| [quinn-cubic-worse-checked-focus-29](results/journey/quinn-cubic-worse-checked-focus-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.087 |
| [quinn-cubic-worse-checked-focus-83](results/journey/quinn-cubic-worse-checked-focus-83.csv) | read-three | 3.309 | — / — | ≥4.632 | ≥0.000 | 3.979 |
| [quinn-cubic-worse-checked-focus-181](results/journey/quinn-cubic-worse-checked-focus-181.csv) | read-three | 1.402 | 4.988 / — | ≥7.465 | ≥0.000 | 2.731 |
| [quinn-bbr-worse-checked-focus-29](results/journey/quinn-bbr-worse-checked-focus-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.737 |
| [quinn-bbr-worse-checked-focus-83](results/journey/quinn-bbr-worse-checked-focus-83.csv) | none | 3.309 | 1.087 / 1.567 | 2.234 | 10.034 | 0.750 |
| [quinn-bbr-worse-checked-focus-181](results/journey/quinn-bbr-worse-checked-focus-181.csv) | focus-B-existing-stream | 1.402 | 1.645 / 2.741 | 3.316 | 11.183 | ≥8.000 |
| [quiche-cubic-worse-checked-focus-29](results/journey/quiche-cubic-worse-checked-focus-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 1.440 |
| [quiche-cubic-worse-checked-focus-83](results/journey/quiche-cubic-worse-checked-focus-83.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 1.010 |
| [quiche-cubic-worse-checked-focus-181](results/journey/quiche-cubic-worse-checked-focus-181.csv) | read-three | 1.423 | — / — | ≥7.450 | ≥0.000 | 0.992 |
| [quiche-bbr2-worse-checked-focus-29](results/journey/quiche-bbr2-worse-checked-focus-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-checked-focus-83](results/journey/quiche-bbr2-worse-checked-focus-83.csv) | read-three | 3.875 | 0.601 / 4.060 | ≥5.025 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-checked-focus-181](results/journey/quiche-bbr2-worse-checked-focus-181.csv) | read-three | 1.427 | 1.105 / — | ≥7.443 | ≥0.000 | ≥8.000 |
| [quinn-cubic-phone-no-waveform-29](results/journey/quinn-cubic-phone-no-waveform-29.csv) | none | 0.915 | 0.644 / 3.353 | 3.353 | 15.217 | 4.878 |
| [quinn-cubic-phone-no-waveform-83](results/journey/quinn-cubic-phone-no-waveform-83.csv) | none | 0.915 | 1.028 / 4.795 | 5.119 | 17.418 | 6.145 |
| [quinn-cubic-phone-no-waveform-181](results/journey/quinn-cubic-phone-no-waveform-181.csv) | none | 0.915 | 0.692 / 2.632 | 2.917 | 10.987 | 6.185 |
| [quinn-bbr-phone-no-waveform-29](results/journey/quinn-bbr-phone-no-waveform-29.csv) | none | 0.915 | 0.352 / 0.936 | 1.671 | 2.336 | 2.792 |
| [quinn-bbr-phone-no-waveform-83](results/journey/quinn-bbr-phone-no-waveform-83.csv) | none | 0.915 | 0.712 / 1.146 | 1.154 | 1.139 | 2.255 |
| [quinn-bbr-phone-no-waveform-181](results/journey/quinn-bbr-phone-no-waveform-181.csv) | none | 0.915 | 0.352 / 0.961 | 1.028 | 3.783 | 3.418 |
| [quiche-cubic-phone-no-waveform-29](results/journey/quiche-cubic-phone-no-waveform-29.csv) | home-full-coverage | 0.926 | 0.325 / 2.130 | 5.332 | 16.171 | 6.653 |
| [quiche-cubic-phone-no-waveform-83](results/journey/quiche-cubic-phone-no-waveform-83.csv) | resume-partial-page | 0.926 | 0.325 / 2.332 | 7.061 | ≥22.000 | ≥8.000 |
| [quiche-cubic-phone-no-waveform-181](results/journey/quiche-cubic-phone-no-waveform-181.csv) | resume-partial-page | 0.926 | 0.325 / 3.948 | 7.109 | ≥22.000 | ≥8.000 |
| [quiche-bbr2-phone-no-waveform-29](results/journey/quiche-bbr2-phone-no-waveform-29.csv) | none | 0.926 | 0.466 / 1.361 | 2.128 | 0.987 | 3.023 |
| [quiche-bbr2-phone-no-waveform-83](results/journey/quiche-bbr2-phone-no-waveform-83.csv) | resume-partial-page | 0.926 | 0.466 / 1.408 | 2.086 | ≥22.000 | ≥8.000 |
| [quiche-bbr2-phone-no-waveform-181](results/journey/quiche-bbr2-phone-no-waveform-181.csv) | none | 0.926 | 0.466 / 1.656 | 2.148 | 1.892 | 3.086 |
| [quinn-cubic-worse-no-waveform-29](results/journey/quinn-cubic-worse-no-waveform-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 4.640 |
| [quinn-cubic-worse-no-waveform-83](results/journey/quinn-cubic-worse-no-waveform-83.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-no-waveform-181](results/journey/quinn-cubic-worse-no-waveform-181.csv) | resume-partial-page | 1.402 | 1.011 / 6.962 | 6.962 | ≥22.000 | ≥8.000 |
| [quinn-bbr-worse-no-waveform-29](results/journey/quinn-bbr-worse-no-waveform-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quinn-bbr-worse-no-waveform-83](results/journey/quinn-bbr-worse-no-waveform-83.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 7.995 |
| [quinn-bbr-worse-no-waveform-181](results/journey/quinn-bbr-worse-no-waveform-181.csv) | focus-B-existing-stream | 1.402 | 1.014 / 2.214 | 2.214 | 12.464 | ≥8.000 |
| [quiche-cubic-worse-no-waveform-29](results/journey/quiche-cubic-worse-no-waveform-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-no-waveform-83](results/journey/quiche-cubic-worse-no-waveform-83.csv) | read-three | 2.829 | 1.472 / — | ≥6.010 | — | — |
| [quiche-cubic-worse-no-waveform-181](results/journey/quiche-cubic-worse-no-waveform-181.csv) | read-three | 1.423 | 1.424 / — | ≥7.450 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-no-waveform-29](results/journey/quiche-bbr2-worse-no-waveform-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 7.237 |
| [quiche-bbr2-worse-no-waveform-83](results/journey/quiche-bbr2-worse-no-waveform-83.csv) | read-three | 2.863 | 1.135 / 5.005 | ≥5.967 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-no-waveform-181](results/journey/quiche-bbr2-worse-no-waveform-181.csv) | read-three | 1.423 | 1.172 / 6.821 | ≥7.443 | ≥0.000 | 7.453 |
| [quinn-cubic-phone-short-window-29](results/journey/quinn-cubic-phone-short-window-29.csv) | none | 0.915 | 0.669 / 4.118 | 4.129 | 16.463 | 5.363 |
| [quinn-cubic-phone-short-window-83](results/journey/quinn-cubic-phone-short-window-83.csv) | resume-partial-page | 0.915 | 0.952 / 4.265 | 4.577 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-short-window-181](results/journey/quinn-cubic-phone-short-window-181.csv) | none | 0.915 | 0.909 / 3.420 | 4.054 | 11.253 | 7.264 |
| [quinn-bbr-phone-short-window-29](results/journey/quinn-bbr-phone-short-window-29.csv) | none | 0.915 | 0.352 / 1.280 | 1.376 | 4.446 | 2.379 |
| [quinn-bbr-phone-short-window-83](results/journey/quinn-bbr-phone-short-window-83.csv) | none | 0.915 | 0.352 / 1.062 | 1.624 | 3.829 | 3.204 |
| [quinn-bbr-phone-short-window-181](results/journey/quinn-bbr-phone-short-window-181.csv) | none | 0.915 | 0.352 / 0.993 | 1.046 | 2.485 | 3.393 |
| [quiche-cubic-phone-short-window-29](results/journey/quiche-cubic-phone-short-window-29.csv) | read-three | 0.925 | 0.676 / 4.369 | ≥7.957 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-short-window-83](results/journey/quiche-cubic-phone-short-window-83.csv) | read-three | 0.925 | 1.247 / — | ≥7.957 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-short-window-181](results/journey/quiche-cubic-phone-short-window-181.csv) | read-three | 0.925 | 0.946 / 7.426 | ≥7.957 | ≥0.000 | 6.729 |
| [quiche-bbr2-phone-short-window-29](results/journey/quiche-bbr2-phone-short-window-29.csv) | none | 0.928 | 0.753 / 1.566 | 2.075 | 3.564 | 3.487 |
| [quiche-bbr2-phone-short-window-83](results/journey/quiche-bbr2-phone-short-window-83.csv) | none | 0.928 | 0.477 / 2.002 | 2.055 | 2.562 | 4.087 |
| [quiche-bbr2-phone-short-window-181](results/journey/quiche-bbr2-phone-short-window-181.csv) | none | 0.928 | 0.839 / 1.496 | 1.755 | 2.426 | 3.824 |
| [quinn-cubic-worse-short-window-29](results/journey/quinn-cubic-worse-short-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 6.469 |
| [quinn-cubic-worse-short-window-83](results/journey/quinn-cubic-worse-short-window-83.csv) | read-three | 3.309 | — / — | ≥4.620 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-short-window-181](results/journey/quinn-cubic-worse-short-window-181.csv) | read-three | 1.402 | 3.913 / — | ≥7.473 | ≥0.000 | ≥8.000 |
| [quinn-bbr-worse-short-window-29](results/journey/quinn-bbr-worse-short-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 6.414 |
| [quinn-bbr-worse-short-window-83](results/journey/quinn-bbr-worse-short-window-83.csv) | focus-B-existing-stream | 3.309 | 0.542 / 2.746 | 2.751 | 11.826 | ≥8.000 |
| [quinn-bbr-worse-short-window-181](results/journey/quinn-bbr-worse-short-window-181.csv) | focus-B-existing-stream | 1.402 | 0.569 / 1.717 | 3.329 | 10.531 | ≥8.000 |
| [quiche-cubic-worse-short-window-29](results/journey/quiche-cubic-worse-short-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-short-window-83](results/journey/quiche-cubic-worse-short-window-83.csv) | read-three | 3.294 | — / — | ≥5.123 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-short-window-181](results/journey/quiche-cubic-worse-short-window-181.csv) | read-three | 1.422 | — / — | ≥7.450 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-short-window-29](results/journey/quiche-bbr2-worse-short-window-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-short-window-83](results/journey/quiche-bbr2-worse-short-window-83.csv) | read-three | 3.867 | 0.600 / — | ≥5.033 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-short-window-181](results/journey/quiche-bbr2-worse-short-window-181.csv) | focus-B-existing-stream | 1.426 | 2.961 / 6.165 | 6.200 | 14.988 | ≥8.000 |
| [quinn-cubic-phone-quiet-resume-29](results/journey/quinn-cubic-phone-quiet-resume-29.csv) | resume-partial-page | 0.915 | 0.669 / 3.494 | 4.119 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-quiet-resume-83](results/journey/quinn-cubic-phone-quiet-resume-83.csv) | resume-partial-page | 0.915 | 0.952 / 4.265 | 4.577 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-quiet-resume-181](results/journey/quinn-cubic-phone-quiet-resume-181.csv) | none | 0.915 | 0.909 / 3.420 | 4.040 | 18.191 | 4.901 |
| [quinn-bbr-phone-quiet-resume-29](results/journey/quinn-bbr-phone-quiet-resume-29.csv) | none | 0.915 | 0.352 / 1.280 | 1.377 | 2.147 | 3.059 |
| [quinn-bbr-phone-quiet-resume-83](results/journey/quinn-bbr-phone-quiet-resume-83.csv) | none | 0.915 | 0.352 / 1.090 | 1.624 | 3.797 | 2.791 |
| [quinn-bbr-phone-quiet-resume-181](results/journey/quinn-bbr-phone-quiet-resume-181.csv) | none | 0.915 | 0.352 / 0.994 | 1.047 | 4.696 | 4.442 |
| [quiche-cubic-phone-quiet-resume-29](results/journey/quiche-cubic-phone-quiet-resume-29.csv) | read-three | 0.926 | 1.513 / — | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-quiet-resume-83](results/journey/quiche-cubic-phone-quiet-resume-83.csv) | read-three | 0.926 | 0.808 / — | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-quiet-resume-181](results/journey/quiche-cubic-phone-quiet-resume-181.csv) | read-three | 0.926 | 0.938 / — | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-phone-quiet-resume-29](results/journey/quiche-bbr2-phone-quiet-resume-29.csv) | none | 0.929 | 0.753 / 1.316 | 1.832 | 1.973 | 3.689 |
| [quiche-bbr2-phone-quiet-resume-83](results/journey/quiche-bbr2-phone-quiet-resume-83.csv) | none | 0.929 | 0.482 / 1.985 | 1.985 | 5.043 | 2.847 |
| [quiche-bbr2-phone-quiet-resume-181](results/journey/quiche-bbr2-phone-quiet-resume-181.csv) | none | 0.929 | 0.850 / 1.754 | 1.928 | 2.953 | 3.389 |
| [quinn-cubic-worse-quiet-resume-29](results/journey/quinn-cubic-worse-quiet-resume-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.087 |
| [quinn-cubic-worse-quiet-resume-83](results/journey/quinn-cubic-worse-quiet-resume-83.csv) | read-three | 3.309 | — / — | ≥4.632 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-quiet-resume-181](results/journey/quinn-cubic-worse-quiet-resume-181.csv) | read-three | 1.402 | 4.988 / — | ≥7.465 | ≥0.000 | ≥8.000 |
| [quinn-bbr-worse-quiet-resume-29](results/journey/quinn-bbr-worse-quiet-resume-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.737 |
| [quinn-bbr-worse-quiet-resume-83](results/journey/quinn-bbr-worse-quiet-resume-83.csv) | focus-B-existing-stream | 3.309 | 1.087 / 1.567 | 2.234 | 10.034 | ≥8.000 |
| [quinn-bbr-worse-quiet-resume-181](results/journey/quinn-bbr-worse-quiet-resume-181.csv) | focus-B-existing-stream | 1.402 | 1.645 / 2.741 | 3.316 | 11.183 | ≥8.000 |
| [quiche-cubic-worse-quiet-resume-29](results/journey/quiche-cubic-worse-quiet-resume-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-quiet-resume-83](results/journey/quiche-cubic-worse-quiet-resume-83.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-quiet-resume-181](results/journey/quiche-cubic-worse-quiet-resume-181.csv) | read-three | 1.423 | — / — | ≥7.450 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-quiet-resume-29](results/journey/quiche-bbr2-worse-quiet-resume-29.err) | open-window | — | — | — | — | — |
| [quiche-bbr2-worse-quiet-resume-83](results/journey/quiche-bbr2-worse-quiet-resume-83.csv) | read-three | 3.875 | 0.601 / — | ≥5.025 | ≥0.000 | 6.382 |
| [quiche-bbr2-worse-quiet-resume-181](results/journey/quiche-bbr2-worse-quiet-resume-181.csv) | read-three | 1.427 | 1.105 / 7.443 | ≥7.443 | ≥0.000 | ≥8.000 |
| [quinn-cubic-phone-renew-page-29](results/journey/quinn-cubic-phone-renew-page-29.csv) | resume-partial-page | 0.915 | 0.669 / 3.494 | 4.119 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-renew-page-83](results/journey/quinn-cubic-phone-renew-page-83.csv) | resume-partial-page | 0.915 | 0.952 / 4.265 | 4.577 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-renew-page-181](results/journey/quinn-cubic-phone-renew-page-181.csv) | none | 0.915 | 0.909 / 3.420 | 4.040 | 18.191 | 4.901 |
| [quinn-bbr-phone-renew-page-29](results/journey/quinn-bbr-phone-renew-page-29.csv) | none | 0.915 | 0.352 / 1.280 | 1.377 | 2.584 | 4.208 |
| [quinn-bbr-phone-renew-page-83](results/journey/quinn-bbr-phone-renew-page-83.csv) | none | 0.915 | 0.352 / 1.090 | 1.624 | 3.797 | 2.791 |
| [quinn-bbr-phone-renew-page-181](results/journey/quinn-bbr-phone-renew-page-181.csv) | none | 0.915 | 0.352 / 0.994 | 1.047 | 4.696 | 4.442 |
| [quiche-cubic-phone-renew-page-29](results/journey/quiche-cubic-phone-renew-page-29.csv) | read-three | 0.926 | 2.731 / — | ≥7.951 | ≥0.000 | 4.041 |
| [quiche-cubic-phone-renew-page-83](results/journey/quiche-cubic-phone-renew-page-83.csv) | read-three | 0.926 | 0.808 / — | ≥7.951 | ≥0.000 | 7.619 |
| [quiche-cubic-phone-renew-page-181](results/journey/quiche-cubic-phone-renew-page-181.csv) | read-three | 0.926 | 0.938 / — | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-phone-renew-page-29](results/journey/quiche-bbr2-phone-renew-page-29.csv) | home-full-coverage | 0.929 | 0.753 / 1.577 | 2.066 | 4.490 | 2.156 |
| [quiche-bbr2-phone-renew-page-83](results/journey/quiche-bbr2-phone-renew-page-83.csv) | none | 0.929 | 0.482 / 2.007 | 2.007 | 4.254 | 5.394 |
| [quiche-bbr2-phone-renew-page-181](results/journey/quiche-bbr2-phone-renew-page-181.csv) | none | 0.929 | 0.850 / 1.734 | 2.645 | 2.481 | 3.751 |
| [quinn-cubic-worse-renew-page-29](results/journey/quinn-cubic-worse-renew-page-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.087 |
| [quinn-cubic-worse-renew-page-83](results/journey/quinn-cubic-worse-renew-page-83.csv) | read-three | 3.309 | — / — | ≥4.632 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-renew-page-181](results/journey/quinn-cubic-worse-renew-page-181.csv) | read-three | 1.402 | 4.988 / — | ≥7.465 | ≥0.000 | ≥8.000 |
| [quinn-bbr-worse-renew-page-29](results/journey/quinn-bbr-worse-renew-page-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.737 |
| [quinn-bbr-worse-renew-page-83](results/journey/quinn-bbr-worse-renew-page-83.csv) | focus-B-existing-stream | 3.309 | 1.087 / 1.567 | 2.234 | 10.034 | ≥8.000 |
| [quinn-bbr-worse-renew-page-181](results/journey/quinn-bbr-worse-renew-page-181.csv) | focus-B-existing-stream | 1.402 | 1.645 / 2.741 | 3.316 | 11.183 | ≥8.000 |
| [quiche-cubic-worse-renew-page-29](results/journey/quiche-cubic-worse-renew-page-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-renew-page-83](results/journey/quiche-cubic-worse-renew-page-83.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-renew-page-181](results/journey/quiche-cubic-worse-renew-page-181.csv) | read-three | 1.423 | — / — | ≥7.450 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-renew-page-29](results/journey/quiche-bbr2-worse-renew-page-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-renew-page-83](results/journey/quiche-bbr2-worse-renew-page-83.csv) | read-three | 3.875 | 0.601 / — | ≥5.025 | ≥0.000 | 7.749 |
| [quiche-bbr2-worse-renew-page-181](results/journey/quiche-bbr2-worse-renew-page-181.csv) | resume-partial-page | 1.427 | 1.105 / 6.176 | 6.768 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-quiet-read-29](results/journey/quinn-cubic-phone-quiet-read-29.csv) | none | 0.915 | 0.681 / 3.425 | 4.035 | 17.235 | 5.016 |
| [quinn-cubic-phone-quiet-read-83](results/journey/quinn-cubic-phone-quiet-read-83.csv) | resume-partial-page | 0.915 | 0.921 / 3.793 | 4.099 | ≥22.000 | ≥8.000 |
| [quinn-cubic-phone-quiet-read-181](results/journey/quinn-cubic-phone-quiet-read-181.csv) | resume-partial-page | 0.915 | 0.921 / 3.088 | 3.346 | ≥22.000 | ≥8.000 |
| [quinn-bbr-phone-quiet-read-29](results/journey/quinn-bbr-phone-quiet-read-29.csv) | none | 0.915 | 0.352 / 1.256 | 1.547 | 2.561 | 2.745 |
| [quinn-bbr-phone-quiet-read-83](results/journey/quinn-bbr-phone-quiet-read-83.csv) | none | 0.915 | 0.352 / 1.007 | 1.428 | 2.212 | 2.926 |
| [quinn-bbr-phone-quiet-read-181](results/journey/quinn-bbr-phone-quiet-read-181.csv) | none | 0.915 | 0.352 / 0.971 | 1.021 | 3.796 | 2.488 |
| [quiche-cubic-phone-quiet-read-29](results/journey/quiche-cubic-phone-quiet-read-29.csv) | read-three | 0.926 | 0.865 / 4.527 | ≥7.951 | ≥0.000 | ≥8.000 |
| [quiche-cubic-phone-quiet-read-83](results/journey/quiche-cubic-phone-quiet-read-83.csv) | read-three | 0.926 | 0.795 / 4.931 | ≥7.951 | ≥0.000 | 3.831 |
| [quiche-cubic-phone-quiet-read-181](results/journey/quiche-cubic-phone-quiet-read-181.csv) | read-three | 0.926 | 0.707 / 4.694 | ≥7.951 | ≥0.000 | 6.556 |
| [quiche-bbr2-phone-quiet-read-29](results/journey/quiche-bbr2-phone-quiet-read-29.csv) | none | 0.929 | 1.069 / 1.395 | 1.981 | 11.222 | 5.231 |
| [quiche-bbr2-phone-quiet-read-83](results/journey/quiche-bbr2-phone-quiet-read-83.csv) | migrated-page-result | 0.929 | 0.498 / 1.356 | 2.069 | 4.236 | 3.790 |
| [quiche-bbr2-phone-quiet-read-181](results/journey/quiche-bbr2-phone-quiet-read-181.csv) | none | 0.929 | 0.891 / 1.523 | 2.401 | 3.468 | 3.277 |
| [quinn-cubic-worse-quiet-read-29](results/journey/quinn-cubic-worse-quiet-read-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.087 |
| [quinn-cubic-worse-quiet-read-83](results/journey/quinn-cubic-worse-quiet-read-83.csv) | read-three | 3.309 | 2.468 / — | ≥4.632 | ≥0.000 | ≥8.000 |
| [quinn-cubic-worse-quiet-read-181](results/journey/quinn-cubic-worse-quiet-read-181.csv) | read-three | 1.402 | 1.964 / — | ≥7.465 | ≥0.000 | ≥8.000 |
| [quinn-bbr-worse-quiet-read-29](results/journey/quinn-bbr-worse-quiet-read-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | 5.737 |
| [quinn-bbr-worse-quiet-read-83](results/journey/quinn-bbr-worse-quiet-read-83.csv) | focus-B-existing-stream | 3.309 | 0.542 / 1.607 | 4.310 | 13.111 | ≥8.000 |
| [quinn-bbr-worse-quiet-read-181](results/journey/quinn-bbr-worse-quiet-read-181.csv) | focus-B-existing-stream | 1.402 | 2.533 / 3.500 | 4.163 | 11.079 | ≥8.000 |
| [quiche-cubic-worse-quiet-read-29](results/journey/quiche-cubic-worse-quiet-read-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-quiet-read-83](results/journey/quiche-cubic-worse-quiet-read-83.csv) | read-three | 3.781 | 1.331 / — | ≥5.118 | ≥0.000 | ≥8.000 |
| [quiche-cubic-worse-quiet-read-181](results/journey/quiche-cubic-worse-quiet-read-181.csv) | read-three | 1.423 | 1.636 / — | ≥7.450 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-quiet-read-29](results/journey/quiche-bbr2-worse-quiet-read-29.csv) | open-window | ≥4.000 | — | ≥0.000 | ≥0.000 | ≥8.000 |
| [quiche-bbr2-worse-quiet-read-83](results/journey/quiche-bbr2-worse-quiet-read-83.csv) | focus-B-existing-stream | 3.875 | 1.017 / 4.920 | 4.920 | 12.411 | ≥8.000 |
| [quiche-bbr2-worse-quiet-read-181](results/journey/quiche-bbr2-worse-quiet-read-181.csv) | focus-B-existing-stream | 1.427 | 1.136 / 2.376 | 6.011 | 13.719 | ≥8.000 |

## First misses preserved from Round 6

| Original | First miss | Round 7 first miss |
|---|---|---|
| [quinn-cubic-phone-full-29](../round6/results/main/quinn-cubic-phone-full-29.csv) | resume-partial-page | resume-partial-page |
| [quinn-cubic-phone-full-83](../round6/results/main/quinn-cubic-phone-full-83.csv) | resume-partial-page | resume-partial-page |
| [quinn-cubic-phone-full-181](../round6/results/main/quinn-cubic-phone-full-181.csv) | none | none |
| [quinn-bbr-phone-full-29](../round6/results/main/quinn-bbr-phone-full-29.csv) | none | none |
| [quinn-bbr-phone-full-83](../round6/results/main/quinn-bbr-phone-full-83.csv) | none | none |
| [quinn-bbr-phone-full-181](../round6/results/main/quinn-bbr-phone-full-181.csv) | none | none |
| [quiche-cubic-phone-full-29](../round6/results/main/quiche-cubic-phone-full-29.csv) | read-three | read-three |
| [quiche-cubic-phone-full-83](../round6/results/main/quiche-cubic-phone-full-83.csv) | read-three | read-three |
| [quiche-cubic-phone-full-181](../round6/results/main/quiche-cubic-phone-full-181.csv) | read-three | read-three |
| [quiche-bbr2-phone-full-29](../round6/results/main/quiche-bbr2-phone-full-29.csv) | none | none |
| [quiche-bbr2-phone-full-83](../round6/results/main/quiche-bbr2-phone-full-83.csv) | none | none |
| [quiche-bbr2-phone-full-181](../round6/results/main/quiche-bbr2-phone-full-181.csv) | none | none |
| [quinn-cubic-worse-full-29](../round6/results/main/quinn-cubic-worse-full-29.csv) | open-window | open-window |
| [quinn-cubic-worse-full-83](../round6/results/main/quinn-cubic-worse-full-83.csv) | read-three | read-three |
| [quinn-cubic-worse-full-181](../round6/results/main/quinn-cubic-worse-full-181.csv) | read-three | read-three |
| [quinn-bbr-worse-full-29](../round6/results/main/quinn-bbr-worse-full-29.csv) | open-window | open-window |
| [quinn-bbr-worse-full-83](../round6/results/main/quinn-bbr-worse-full-83.csv) | focus-B-existing-stream | focus-B-existing-stream |
| [quinn-bbr-worse-full-181](../round6/results/main/quinn-bbr-worse-full-181.csv) | focus-B-existing-stream | focus-B-existing-stream |
| [quiche-cubic-worse-full-29](../round6/results/main/quiche-cubic-worse-full-29.csv) | open-window | open-window |
| [quiche-cubic-worse-full-83](../round6/results/main/quiche-cubic-worse-full-83.csv) | open-window | open-window |
| [quiche-cubic-worse-full-181](../round6/results/main/quiche-cubic-worse-full-181.csv) | read-three | read-three |
| [quiche-bbr2-worse-full-29](../round6/results/main/quiche-bbr2-worse-full-29.csv) | open-window | open-window |
| [quiche-bbr2-worse-full-83](../round6/results/main/quiche-bbr2-worse-full-83.csv) | read-three | read-three |
| [quiche-bbr2-worse-full-181](../round6/results/main/quiche-bbr2-worse-full-181.csv) | read-three | read-three |
