module ChessTest exposing (suite)

import Chess
import Dict
import Expect
import Test exposing (Test, describe, test)


start : String
start =
    "RNBQKBNRPPPPPPPP" ++ String.repeat 32 "." ++ "pppppppprnbqkbnr"


suite : Test
suite =
    describe "Chess"
        [ test "square names round trip" <|
            \_ ->
                List.range 0 63
                    |> List.map (\sq -> Chess.squareFromName (Chess.squareName sq))
                    |> Expect.equal (List.map Just (List.range 0 63))
        , test "e2 is square 12" <|
            \_ -> Chess.squareFromName "e2" |> Expect.equal (Just 12)
        , test "destinations from the legal move list" <|
            \_ ->
                Chess.destinations [ "e2e3", "e2e4", "g1f3" ] 12
                    |> Expect.equal [ 20, 28 ]
        , test "grades by destination, best promotion wins" <|
            \_ ->
                Chess.grades (Dict.fromList [ ( "e7e8q", 0 ), ( "e7e8n", 3 ), ( "e7d8r", 2 ), ( "e7d8q", 1 ), ( "g1f3", 0 ) ]) 52
                    |> Dict.toList
                    |> Expect.equal [ ( 59, 1 ), ( 60, 0 ) ]
        , test "a plain move" <|
            \_ ->
                Chess.applyMove "e2e4" start
                    |> (\b -> ( Chess.pieceAt b 12, Chess.pieceAt b 28 ))
                    |> Expect.equal ( Nothing, Just 'P' )
        , test "castling moves the rook" <|
            \_ ->
                let
                    b =
                        "R...K..R" ++ String.repeat 48 "." ++ "....k..."
                in
                Chess.applyMove "e1g1" b
                    |> String.left 8
                    |> Expect.equal "R....RK."
        , test "long castling" <|
            \_ ->
                let
                    b =
                        "R...K..R" ++ String.repeat 48 "." ++ "....k..."
                in
                Chess.applyMove "e1c1" b
                    |> String.left 8
                    |> Expect.equal "..KR...R"
        , test "en passant takes the pawn" <|
            \_ ->
                let
                    b =
                        String.repeat 32 "." ++ "....Pp.." ++ String.repeat 24 "."
                in
                Chess.applyMove "e5f6" b
                    |> (\after -> ( Chess.pieceAt after 37, Chess.pieceAt after 45 ))
                    |> Expect.equal ( Nothing, Just 'P' )
        , test "black promotes to a black queen" <|
            \_ ->
                let
                    b =
                        String.repeat 8 "." ++ "p......." ++ String.repeat 48 "."
                in
                Chess.applyMove "a2a1q" b
                    |> (\after -> Chess.pieceAt after 0)
                    |> Expect.equal (Just 'q')
        , test "captures and material" <|
            \_ ->
                let
                    b =
                        Chess.applyMove "d8d1" (String.left 3 start ++ "." ++ String.dropLeft 4 start)
                in
                Chess.captures b
                    |> Expect.equal { byWhite = [], byBlack = [ 'Q' ], advantage = -9 }
        , test "relocate ignores the rules, and castling" <|
            \_ ->
                [ Chess.relocate 4 6 start, Chess.relocate 0 56 start, Chess.relocate 20 0 start ]
                    |> Expect.equal
                        [ "RNBQ.BKRPPPPPPPP" ++ String.dropLeft 16 start
                        , ".NBQKBNR" ++ String.slice 8 56 start ++ "Rnbqkbnr"
                        , start
                        ]
        , test "ready-made boards" <|
            \_ ->
                [ Chess.start
                , Chess.filled 'q'
                , Chess.boardOf [ ( "a1", 'K' ), ( "h8", 'k' ) ]
                ]
                    |> Expect.equal
                        [ start
                        , String.repeat 16 "Q" ++ String.repeat 32 "." ++ String.repeat 16 "q"
                        , "K" ++ String.repeat 62 "." ++ "k"
                        ]
        , test "filling only empty starting squares, on the piece's side" <|
            \_ ->
                [ Chess.fillEmpty 'Q' (Chess.boardOf [ ( "e1", 'K' ), ( "a2", 'n' ), ( "e5", 'k' ) ])
                , Chess.fillEmpty 'p' start
                ]
                    |> Expect.equal
                        [ "QQQQKQQQnQQQQQQQ" ++ String.repeat 20 "." ++ "k" ++ String.repeat 27 "."
                        , start
                        ]
        , test "check and checkmate anywhere, with no turns" <|
            \_ ->
                let
                    of_ =
                        Chess.boardOf >> Chess.alarm Nothing

                    -- Black's king is boxed in by its own pawns.
                    backRank more =
                        of_ ([ ( "g1", 'K' ), ( "e8", 'R' ), ( "g8", 'k' ), ( "f7", 'p' ), ( "g7", 'p' ), ( "h7", 'p' ) ] ++ more)
                in
                [ Chess.alarm Nothing start
                , of_ []
                , backRank []
                , backRank [ ( "a4", 'b' ) ]
                , backRank [ ( "g6", 'n' ) ]
                , backRank [ ( "a4", 'b' ), ( "d7", 'P' ) ]
                , of_ [ ( "e4", 'K' ), ( "d5", 'p' ) ]
                , of_ [ ( "e4", 'K' ), ( "d3", 'p' ) ]
                , of_ [ ( "a1", 'K' ), ( "b2", 'q' ), ( "c3", 'k' ) ]
                , of_ [ ( "a1", 'K' ), ( "b2", 'q' ) ]
                , of_ [ ( "e1", 'K' ), ( "e2", 'k' ) ]
                , of_ [ ( "h8", 'k' ), ( "g8", 'r' ), ( "g7", 'p' ), ( "h7", 'p' ), ( "f7", 'N' ) ]
                , of_ [ ( "a1", 'R' ), ( "a8", 'k' ), ( "h8", 'k' ) ]
                ]
                    |> Expect.equal
                        [ Nothing
                        , Nothing
                        , Just (Chess.Checkmate "black")
                        , Just (Chess.Check "black")
                        , Just (Chess.Check "black")
                        , Just (Chess.Checkmate "black")
                        , Just (Chess.Check "white")
                        , Nothing
                        , Just (Chess.Checkmate "white")
                        , Just (Chess.Check "white")
                        , Just Chess.BothInCheck
                        , Just (Chess.Checkmate "black")
                        , Just (Chess.Check "black")
                        ]
        , test "taking en passant can be the only way out" <|
            \_ ->
                let
                    -- e2-e4 checks the king on d5; only the pawn on d4 can help.
                    board =
                        Chess.boardOf
                            [ ( "d5", 'k' ), ( "e4", 'P' ), ( "d4", 'p' ), ( "c1", 'R' ), ( "h6", 'R' ), ( "a5", 'R' ), ( "h1", 'K' ), ( "g5", 'N' ), ( "c5", 'p' ), ( "e5", 'p' ) ]
                in
                [ Chess.alarm (Just ( 12, 28 )) board, Chess.alarm Nothing board ]
                    |> Expect.equal [ Just (Chess.Check "black"), Just (Chess.Checkmate "black") ]
        , test "clock formats" <|
            \_ ->
                [ 300000, 61000, 59001, 9400, 0, 3725000 ]
                    |> List.map Chess.formatClock
                    |> Expect.equal [ "5:00", "1:01", "1:00", "9.4", "0.0", "1:02:05" ]
        ]
