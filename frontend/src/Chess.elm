module Chess exposing
    ( Alarm(..)
    , Captures
    , alarm
    , applyMove
    , boardOf
    , captures
    , checkedKings
    , destinations
    , fileOf
    , fillEmpty
    , filled
    , formatClock
    , grades
    , isPromotion
    , pieceAt
    , pieceColor
    , pieceFile
    , rankOf
    , relocate
    , setAt
    , squareFromName
    , squareName
    , start
    )

{-| Board helpers. The server knows the rules; the app only needs to read
the board string (64 characters, a1 first, `PNBRQK` white and `pnbrqk`
black), pick out where a piece may go from the server's legal move list,
and draw a move straight away while the server confirms it.
-}

import Dict


fileOf : Int -> Int
fileOf sq =
    modBy 8 sq


rankOf : Int -> Int
rankOf sq =
    sq // 8


squareName : Int -> String
squareName sq =
    String.fromChar (Char.fromCode (97 + fileOf sq)) ++ String.fromInt (rankOf sq + 1)


squareFromName : String -> Maybe Int
squareFromName name =
    case String.toList name of
        [ f, r ] ->
            let
                file =
                    Char.toCode f - 97

                rank =
                    Char.toCode r - 49
            in
            if file >= 0 && file < 8 && rank >= 0 && rank < 8 then
                Just (rank * 8 + file)

            else
                Nothing

        _ ->
            Nothing


pieceAt : String -> Int -> Maybe Char
pieceAt board sq =
    case String.uncons (String.slice sq (sq + 1) board) of
        Just ( '.', _ ) ->
            Nothing

        Just ( c, _ ) ->
            Just c

        Nothing ->
            Nothing


pieceColor : Char -> String
pieceColor c =
    if Char.isUpper c then
        "white"

    else
        "black"


{-| The image name for a piece: `wN`, `bQ`, ...
-}
pieceFile : Char -> String
pieceFile c =
    (if Char.isUpper c then
        "w"

     else
        "b"
    )
        ++ String.fromChar (Char.toUpper c)


{-| Squares the piece on `from` may move to, from the legal UCI moves.
-}
destinations : List String -> Int -> List Int
destinations legal from =
    let
        name =
            squareName from
    in
    legal
        |> List.filter (\m -> String.left 2 m == name)
        |> List.filterMap (\m -> squareFromName (String.slice 2 4 m))


{-| The coach's grade (0 best .. 4 bad) for each square the piece on `from`
can go to, from its grades by UCI move. A promotion square takes the best
of its promotions.
-}
grades : Dict.Dict String Int -> Int -> Dict.Dict Int Int
grades byMove from =
    let
        name =
            squareName from
    in
    Dict.foldl
        (\m g acc ->
            if String.left 2 m == name then
                case squareFromName (String.slice 2 4 m) of
                    Just to ->
                        Dict.update to (\old -> Just (min g (Maybe.withDefault g old))) acc

                    Nothing ->
                        acc

            else
                acc
        )
        Dict.empty
        byMove


isPromotion : List String -> Int -> Int -> Bool
isPromotion legal from to =
    List.member (squareName from ++ squareName to ++ "q") legal


setAt : Int -> Char -> String -> String
setAt sq c board =
    String.left sq board ++ String.fromChar c ++ String.dropLeft (sq + 1) board


{-| The board a game starts from.
-}
start : String
start =
    "RNBQKBNRPPPPPPPP................................pppppppprnbqkbnr"


{-| The start of a game with every piece this one, each side in its colour.
-}
filled : Char -> String
filled c =
    String.map
        (\p ->
            if not (Char.isAlpha p) then
                p

            else if Char.isUpper p then
                Char.toUpper c

            else
                Char.toLower c
        )
        start


{-| Puts this piece on its own side's starting squares that have nothing on
them.
-}
fillEmpty : Char -> String -> String
fillEmpty c board =
    List.foldl
        (\sq b ->
            if pieceAt b sq == Nothing && Maybe.map pieceColor (pieceAt start sq) == Just (pieceColor c) then
                setAt sq c b

            else
                b
        )
        board
        (List.range 0 63)


{-| A board with just these pieces: `[ ( "e1", 'K' ), ... ]`.
-}
boardOf : List ( String, Char ) -> String
boardOf pieces =
    List.foldl
        (\( name, c ) board ->
            squareFromName name |> Maybe.map (\sq -> setAt sq c board) |> Maybe.withDefault board
        )
        (String.repeat 64 ".")
        pieces


{-| Picks up whatever's on one square and puts it on another, whatever the
rules say. Nothing changes if there's nothing to pick up.
-}
relocate : Int -> Int -> String -> String
relocate from to board =
    case pieceAt board from of
        Just c ->
            board |> setAt from '.' |> setAt to c

        Nothing ->
            board


{-| Whose king is in trouble, by colour.
-}
type Alarm
    = Check String
    | Checkmate String
    | BothInCheck


{-| Check or checkmate in any position, however odd. A free board has no
turns, so it's checkmate if the side in check couldn't get out of it moving
next. `last` is the move just made: it may allow taking en passant.
-}
alarm : Maybe ( Int, Int ) -> String -> Maybe Alarm
alarm last board =
    case checkedKings board |> List.filterMap (pieceAt board) of
        [] ->
            Nothing

        c :: rest ->
            let
                side =
                    pieceColor c
            in
            if List.any (\k -> pieceColor k /= side) rest then
                Just BothInCheck

            else if List.any (\next -> not (List.any (\sq -> Maybe.map pieceColor (pieceAt next sq) == Just side) (checkedKings next))) (movesFor side last board) then
                Just (Check side)

            else
                Just (Checkmate side)


{-| The squares of all the kings under attack.
-}
checkedKings : String -> List Int
checkedKings board =
    (String.indexes "K" board ++ String.indexes "k" board)
        |> List.filter (attacked board)


straight : List ( Int, Int )
straight =
    [ ( 1, 0 ), ( -1, 0 ), ( 0, 1 ), ( 0, -1 ) ]


diagonal : List ( Int, Int )
diagonal =
    [ ( 1, 1 ), ( 1, -1 ), ( -1, 1 ), ( -1, -1 ) ]


jumps : List ( Int, Int )
jumps =
    [ ( 1, 2 ), ( 2, 1 ), ( -1, 2 ), ( -2, 1 ), ( 1, -2 ), ( 2, -1 ), ( -1, -2 ), ( -2, -1 ) ]


step : Int -> ( Int, Int ) -> Maybe Int
step sq ( df, dr ) =
    let
        file =
            fileOf sq + df

        rank =
            rankOf sq + dr
    in
    if file >= 0 && file < 8 && rank >= 0 && rank < 8 then
        Just (rank * 8 + file)

    else
        Nothing


{-| The squares a sliding piece sees one way: up to the first piece, and it.
-}
ray : String -> Int -> ( Int, Int ) -> List Int
ray board sq dir =
    case step sq dir of
        Just to ->
            if pieceAt board to == Nothing then
                to :: ray board to dir

            else
                [ to ]

        Nothing ->
            []


forward : String -> Int
forward side =
    if side == "white" then
        1

    else
        -1


{-| Whether the other side attacks the piece here.
-}
attacked : String -> Int -> Bool
attacked board sq =
    let
        side =
            pieceAt board sq |> Maybe.map pieceColor |> Maybe.withDefault "white"

        enemy kinds to =
            case pieceAt board to of
                Just c ->
                    pieceColor c /= side && List.member (Char.toLower c) kinds

                Nothing ->
                    False

        near kinds dirs =
            List.any (enemy kinds) (List.filterMap (step sq) dirs)

        far kinds dirs =
            List.any (\d -> List.any (enemy kinds) (ray board sq d)) dirs
    in
    far [ 'q', 'r' ] straight
        || far [ 'q', 'b' ] diagonal
        || near [ 'n' ] jumps
        || near [ 'k' ] (straight ++ diagonal)
        || near [ 'p' ] [ ( 1, forward side ), ( -1, forward side ) ]


{-| Every board one move by this side could make, without asking whether it
leaves its own king in check. No castling: it's never a way out of check.
-}
movesFor : String -> Maybe ( Int, Int ) -> String -> List String
movesFor side last board =
    let
        free to =
            pieceAt board to == Nothing

        theirs to =
            Maybe.map pieceColor (pieceAt board to) |> Maybe.map ((/=) side) |> Maybe.withDefault False

        ahead =
            forward side

        -- The square a pawn that just went two squares passed over.
        passed =
            case last of
                Just ( from, to ) ->
                    if
                        (to - from == -16 * ahead)
                            && (Maybe.map Char.toLower (pieceAt board to) == Just 'p')
                            && theirs to
                            && free from
                            && free (to + 8 * ahead)
                            && (rankOf from == pawnRank (-ahead))
                    then
                        Just (to + 8 * ahead)

                    else
                        Nothing

                Nothing ->
                    Nothing

        pawnRank dir =
            if dir > 0 then
                1

            else
                6

        pawn from =
            let
                one =
                    step from ( 0, ahead ) |> Maybe.map (\to -> List.filter free [ to ]) |> Maybe.withDefault []

                two =
                    if rankOf from == pawnRank ahead && one /= [] then
                        List.filter free [ from + 16 * ahead ]

                    else
                        []

                sides =
                    List.filterMap (step from) [ ( 1, ahead ), ( -1, ahead ) ]
            in
            List.map (\to -> relocate from to board) (one ++ two ++ List.filter theirs sides)
                ++ (sides
                        |> List.filter (\to -> Just to == passed)
                        |> List.map (\to -> relocate from to board |> setAt (to - 8 * ahead) '.')
                   )

        go from squares =
            squares
                |> List.filter (\to -> free to || theirs to)
                |> List.map (\to -> relocate from to board)

        moves sq =
            case pieceAt board sq of
                Just c ->
                    if pieceColor c /= side then
                        []

                    else
                        case Char.toLower c of
                            'p' ->
                                pawn sq

                            'n' ->
                                go sq (List.filterMap (step sq) jumps)

                            'k' ->
                                go sq (List.filterMap (step sq) (straight ++ diagonal))

                            'r' ->
                                go sq (List.concatMap (ray board sq) straight)

                            'b' ->
                                go sq (List.concatMap (ray board sq) diagonal)

                            _ ->
                                go sq (List.concatMap (ray board sq) (straight ++ diagonal))

                Nothing ->
                    []
    in
    List.concatMap moves (List.range 0 63)


{-| Draws a move on the board: castling moves the rook, en passant takes
the pawn, a fifth letter promotes. The server's answer replaces it.
-}
applyMove : String -> String -> String
applyMove uci board =
    case ( squareFromName (String.slice 0 2 uci), squareFromName (String.slice 2 4 uci) ) of
        ( Just from, Just to ) ->
            case pieceAt board from of
                Nothing ->
                    board

                Just p ->
                    let
                        upper =
                            Char.toUpper p

                        moved =
                            case String.uncons (String.dropLeft 4 uci) of
                                Just ( promo, _ ) ->
                                    if Char.isUpper p then
                                        Char.toUpper promo

                                    else
                                        promo

                                Nothing ->
                                    p

                        base =
                            board |> setAt from '.' |> setAt to moved

                        df =
                            fileOf to - fileOf from
                    in
                    if upper == 'K' && abs df == 2 then
                        let
                            ( rookFrom, rookTo ) =
                                if df > 0 then
                                    ( to + 1, to - 1 )

                                else
                                    ( to - 2, to + 1 )
                        in
                        case pieceAt base rookFrom of
                            Just r ->
                                base |> setAt rookFrom '.' |> setAt rookTo r

                            Nothing ->
                                base

                    else if upper == 'P' && df /= 0 && pieceAt board to == Nothing then
                        setAt (rankOf from * 8 + fileOf to) '.' base

                    else
                        base

        _ ->
            board


type alias Captures =
    { byWhite : List Char
    , byBlack : List Char
    , advantage : Int
    }


{-| What each side has taken (from the pieces missing off the board), and
the material lead (positive: white is ahead).
-}
captures : String -> Captures
captures board =
    let
        count =
            String.foldl (\c d -> Dict.update c (\n -> Just (Maybe.withDefault 0 n + 1)) d) Dict.empty board

        have c =
            Dict.get c count |> Maybe.withDefault 0

        full =
            [ ( 'q', 1 ), ( 'r', 2 ), ( 'b', 2 ), ( 'n', 2 ), ( 'p', 8 ) ]

        value c =
            case Char.toLower c of
                'q' ->
                    9

                'r' ->
                    5

                'b' ->
                    3

                'n' ->
                    3

                'p' ->
                    1

                _ ->
                    0

        missing toCase =
            List.concatMap (\( c, n ) -> List.repeat (max 0 (n - have (toCase c))) (toCase c)) full

        material isUpper =
            String.foldl
                (\c sum ->
                    if Char.isAlpha c && Char.isUpper c == isUpper then
                        sum + value c

                    else
                        sum
                )
                0
                board
    in
    { byWhite = missing identity
    , byBlack = missing Char.toUpper
    , advantage = material True - material False
    }


{-| `5:00`, `0:42`, and tenths under ten seconds: `9.4`.
-}
formatClock : Int -> String
formatClock ms =
    let
        clamped =
            max 0 ms
    in
    if clamped < 10000 then
        String.fromInt (clamped // 1000) ++ "." ++ String.fromInt (modBy 10 (clamped // 100))

    else
        let
            total =
                (clamped + 999) // 1000

            h =
                total // 3600

            m =
                modBy 60 (total // 60)

            s =
                modBy 60 total

            pad n =
                String.padLeft 2 '0' (String.fromInt n)
        in
        if h > 0 then
            String.fromInt h ++ ":" ++ pad m ++ ":" ++ pad s

        else
            String.fromInt m ++ ":" ++ pad s
