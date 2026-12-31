module Api exposing
    ( Board
    , BoardInvite
    , Call
    , Champion
    , ChatMessage
    , Clock
    , Friend
    , Game
    , GameScore
    , Hint
    , Invite
    , Ladder
    , Leaderboard
    , Live
    , Me
    , Note
    , PastSeason
    , Played
    , Player
    , Prefs
    , Profile
    , Rank
    , Ranks
    , Score
    , Seat
    , ServerMsg(..)
    , Setup
    , Standing
    , Status(..)
    , Summary
    , acceptFriend
    , addByLink
    , addFriend
    , answerInvite
    , askFriend
    , claim
    , createGame
    , declineBoard
    , deleteSetup
    , errorText
    , friendCode
    , friendLink
    , gameDecoder
    , invite
    , inviteToBoard
    , isOffline
    , leaderboard
    , liveDecoder
    , me
    , moreGames
    , myBoard
    , player
    , prefsJson
    , removeFriend
    , saveSetup
    , searchNames
    , serverMsgDecoder
    , setName
    , setPrefs
    , setups
    , signIn
    , signOut
    , summaryDecoder
    )

{-| The server's JSON, and the RPC calls. Game state arrives over the
game's websocket (`serverMsgDecoder`); everything else is `POST /rpc/{method}`.
-}

import Dict
import Http
import Json.Decode as D exposing (Decoder)
import Json.Encode as E


type alias Player =
    { id : Int
    , name : String
    , email : Maybe String
    , claimed : Bool
    , prefs : Maybe Prefs
    }


{-| How you like the app set up: `coach` for new games against the computer,
`coachHelp` for the coach's "Show moves", and whether the moves and chat
panels are open.
-}
type alias Prefs =
    { coach : Bool
    , coachHelp : Bool
    , moves : Bool
    , chat : Bool
    }


{-| `games` is the first of them, `total` how many there are (`moreGames` has the rest).
-}
type alias Me =
    { player : Player
    , games : List Summary
    , total : Int
    }


type Status
    = Waiting
    | Active
    | Over


type alias Summary =
    { id : String
    , status : Status
    , result : Maybe String
    , reason : Maybe String
    , clock : Maybe ( Int, Int )
    , plies : Int
    , board : String
    , turn : String
    , updatedAt : String
    , white : Maybe String
    , black : Maybe String
    , you : String
    }


type alias Seat =
    { name : String
    , claimed : Bool
    , online : Bool
    , bot : Bool

    -- On the ladder, when both players are people.
    , rank : Maybe Rank
    }


type alias Clock =
    { base : Int
    , inc : Int
    , white : Int
    , black : Int
    , running : Maybe String
    }


type alias ChatMessage =
    { id : Int
    , name : String
    , text : String
    , side : Maybe String
    , mine : Bool
    }


{-| The game's video call: whether you're in it, whether a player (other than
you) is, and the names of everyone else in it, players first. The same id
carries on through rematches.
-}
type alias Call =
    { id : String
    , you : Bool
    , them : Bool
    , others : List String
    }


{-| Everyone else here to watch: how many, and the first few names.
-}
type alias Watchers =
    { count : Int
    , names : List String
    }


type alias Game =
    { id : String
    , status : Status
    , white : Maybe Seat
    , black : Maybe Seat
    , you : Maybe String
    , creator : Bool
    , moves : List String
    , sans : List String
    , boards : List String
    , turn : String
    , legal : List String
    , check : Maybe String
    , lastMove : Maybe ( String, String )
    , result : Maybe String
    , reason : Maybe String
    , clock : Maybe Clock
    , drawOffer : Maybe String
    , rematchOffer : Maybe String
    , rematchId : Maybe String
    , chat : List ChatMessage
    , coach : Bool
    , coached : Bool
    , hint : Maybe Hint
    , ranks : Maybe Ranks
    , notes : List Note
    , call : Maybe Call

    -- How you stand with the person you're playing: `Friend.status` or "none".
    , friend : Maybe String

    -- Your waiting game: the friend it's for, and whether they said not now.
    , invited : Maybe ( String, Bool )
    , watchers : Watchers

    -- Once it's over: what you got for it on the ladder.
    , score : Maybe GameScore
    }


{-| What every open page is kept up to date with, over the live socket.
-}
type alias Live =
    { friends : List Friend
    , played : List Played
    , invites : List Invite
    , boardInvites : List BoardInvite
    }


{-| A friend asking you over to their free-form board.
-}
type alias BoardInvite =
    { board : String
    , name : String
    }


{-| `status` is "friend", "incoming" (they asked you) or "outgoing". `game`
is the one they're playing right now, and `board` their free-form board while
they're at it.
-}
type alias Friend =
    { id : Int
    , name : String
    , status : String
    , online : Bool
    , game : Maybe String
    , board : Maybe String
    }


{-| Someone you've played who isn't a friend yet, and the game.
-}
type alias Played =
    { game : String
    , name : String
    }


{-| A friend waiting for you to play. `you` is the side left for you.
-}
type alias Invite =
    { game : String
    , name : String
    , clock : Maybe ( Int, Int )
    , you : String
    }


{-| The coach's take on one of your moves. `ply` counts plies once the move
is on the board; `eval` is from white's side, in centipawns.
-}
type alias Note =
    { ply : Int
    , verdict : String
    , text : String
    , best : Maybe ( String, String )
    , reply : Maybe ( String, String )
    , eval : Int
    , mate : Maybe Int
    }


type alias Hint =
    { ply : Int
    , uci : String
    , san : String
    , nudge : String
    }


{-| The coach's grade for every move on your turn, by UCI: 0 is the best,
then good, fine, dubious, bad.
-}
type alias Ranks =
    { ply : Int
    , moves : Dict.Dict String Int
    }


{-| The free-form board. `board` is 64 characters like a game's; `rev` counts
its changes. `mine` is whether you can move things. The call's `them` is the
owner being in it.
-}
type alias Board =
    { id : String
    , owner : String
    , ownerHere : Bool
    , mine : Bool
    , board : String
    , last : Maybe ( Int, Int )
    , rev : Int
    , undo : Bool
    , redo : Bool
    , watchers : Watchers
    , call : Maybe Call

    -- Player ids, for the owner: friends asked over, those who said not now,
    -- and who's watching.
    , asked : List Int
    , declined : List Int
    , here : List Int
    }


{-| A position saved by name.
-}
type alias Setup =
    { id : Int
    , name : String
    , board : String
    }


type ServerMsg
    = State Game
    | BoardState Board
    | Typing String
    | Problem String
      -- From the page itself: something it couldn't send, and the chat
      -- messages still on their way.
    | Notice String
    | Unsent (List String)



-- DECODERS


andMap : Decoder a -> Decoder (a -> b) -> Decoder b
andMap =
    D.map2 (|>)


field : String -> Decoder a -> Decoder (a -> b) -> Decoder b
field name d =
    andMap (D.field name d)


maybe : String -> Decoder a -> Decoder (Maybe a -> b) -> Decoder b
maybe name d =
    andMap (D.oneOf [ D.field name (D.nullable d), D.succeed Nothing ])


statusDecoder : Decoder Status
statusDecoder =
    D.string
        |> D.map
            (\s ->
                case s of
                    "waiting" ->
                        Waiting

                    "active" ->
                        Active

                    _ ->
                        Over
            )


playerDecoder : Decoder Player
playerDecoder =
    D.succeed Player
        |> field "id" D.int
        |> field "name" D.string
        |> maybe "email" D.string
        |> field "claimed" D.bool
        |> maybe "prefs" prefsDecoder


tcDecoder : Decoder ( Int, Int )
tcDecoder =
    D.map2 Tuple.pair (D.field "base" D.int) (D.field "inc" D.int)


liveDecoder : Decoder Live
liveDecoder =
    D.map4 Live
        (D.field "friends"
            (D.list
                (D.map6 Friend
                    (D.field "id" D.int)
                    (D.field "name" D.string)
                    (D.field "status" D.string)
                    (D.field "online" D.bool)
                    (D.field "game" (D.nullable D.string))
                    (D.field "board" (D.nullable D.string))
                )
            )
        )
        (D.field "played" (D.list (D.map2 Played (D.field "game" D.string) (D.field "name" D.string))))
        (D.field "invites"
            (D.list
                (D.map4 Invite
                    (D.field "game" D.string)
                    (D.field "name" D.string)
                    (D.field "clock" (D.nullable tcDecoder))
                    (D.field "you" D.string)
                )
            )
        )
        (D.field "boardInvites" (D.list (D.map2 BoardInvite (D.field "board" D.string) (D.field "name" D.string))))


summaryDecoder : Decoder Summary
summaryDecoder =
    D.succeed Summary
        |> field "id" D.string
        |> field "status" statusDecoder
        |> maybe "result" D.string
        |> maybe "reason" D.string
        |> maybe "clock" tcDecoder
        |> field "plies" D.int
        |> field "board" D.string
        |> field "turn" D.string
        |> field "updatedAt" D.string
        |> maybe "white" D.string
        |> maybe "black" D.string
        |> field "you" D.string


seatDecoder : Decoder Seat
seatDecoder =
    D.map5 Seat
        (D.field "name" D.string)
        (D.field "claimed" D.bool)
        (D.field "online" D.bool)
        (D.oneOf [ D.field "bot" D.bool, D.succeed False ])
        (D.oneOf [ D.field "rank" (D.map Just rankDecoder), D.succeed Nothing ])


clockDecoder : Decoder Clock
clockDecoder =
    D.succeed Clock
        |> field "base" D.int
        |> field "inc" D.int
        |> field "white" D.int
        |> field "black" D.int
        |> maybe "running" D.string


pairDecoder : Decoder ( String, String )
pairDecoder =
    D.map2 Tuple.pair (D.index 0 D.string) (D.index 1 D.string)


gameDecoder : Decoder Game
gameDecoder =
    D.succeed Game
        |> field "id" D.string
        |> field "status" statusDecoder
        |> maybe "white" seatDecoder
        |> maybe "black" seatDecoder
        |> maybe "you" D.string
        |> field "creator" D.bool
        |> field "moves" (D.list D.string)
        |> field "sans" (D.list D.string)
        |> field "boards" (D.list D.string)
        |> field "turn" D.string
        |> field "legal" (D.list D.string)
        |> maybe "check" D.string
        |> maybe "lastMove" pairDecoder
        |> maybe "result" D.string
        |> maybe "reason" D.string
        |> maybe "clock" clockDecoder
        |> maybe "drawOffer" D.string
        |> maybe "rematchOffer" D.string
        |> maybe "rematchId" D.string
        |> andMap (D.oneOf [ D.field "chat" (D.list chatDecoder), D.succeed [] ])
        |> andMap (D.oneOf [ D.field "coach" D.bool, D.succeed False ])
        |> andMap (D.oneOf [ D.field "coached" D.bool, D.succeed False ])
        |> maybe "hint" hintDecoder
        |> maybe "ranks" ranksDecoder
        |> andMap (D.oneOf [ D.field "notes" (D.list noteDecoder), D.succeed [] ])
        |> maybe "call" callDecoder
        |> maybe "friend" D.string
        |> maybe "invited" (D.map2 Tuple.pair (D.field "name" D.string) (D.field "declined" D.bool))
        |> andMap (D.oneOf [ D.field "watchers" watchersDecoder, D.succeed (Watchers 0 []) ])
        |> maybe "score" gameScoreDecoder


callDecoder : Decoder Call
callDecoder =
    D.map4 Call (D.field "id" D.string) (D.field "you" D.bool) (D.field "them" D.bool) (D.field "others" (D.list D.string))


watchersDecoder : Decoder Watchers
watchersDecoder =
    D.map2 Watchers (D.field "count" D.int) (D.field "names" (D.list D.string))


boardDecoder : Decoder Board
boardDecoder =
    D.succeed Board
        |> field "id" D.string
        |> field "owner" D.string
        |> field "ownerHere" D.bool
        |> field "mine" D.bool
        |> field "board" D.string
        |> maybe "last" (D.map2 Tuple.pair (D.index 0 D.int) (D.index 1 D.int))
        |> field "rev" D.int
        |> field "undo" D.bool
        |> field "redo" D.bool
        |> field "watchers" watchersDecoder
        |> maybe "call" callDecoder
        |> field "asked" (D.list D.int)
        |> field "declined" (D.list D.int)
        |> field "here" (D.list D.int)


sanUci : Decoder ( String, String )
sanUci =
    D.map2 Tuple.pair (D.field "san" D.string) (D.field "uci" D.string)


noteDecoder : Decoder Note
noteDecoder =
    D.succeed Note
        |> field "ply" D.int
        |> field "verdict" D.string
        |> field "text" D.string
        |> maybe "best" sanUci
        |> maybe "reply" sanUci
        |> field "eval" D.int
        |> maybe "mate" D.int


hintDecoder : Decoder Hint
hintDecoder =
    D.map4 Hint
        (D.field "ply" D.int)
        (D.field "uci" D.string)
        (D.field "san" D.string)
        (D.field "nudge" D.string)


ranksDecoder : Decoder Ranks
ranksDecoder =
    D.map2 Ranks
        (D.field "ply" D.int)
        (D.field "moves" (D.dict D.int))


chatDecoder : Decoder ChatMessage
chatDecoder =
    D.map5 ChatMessage
        (D.field "id" D.int)
        (D.field "name" D.string)
        (D.field "text" D.string)
        (D.oneOf [ D.field "side" (D.nullable D.string), D.succeed Nothing ])
        (D.field "mine" D.bool)


serverMsgDecoder : Decoder ServerMsg
serverMsgDecoder =
    D.field "type" D.string
        |> D.andThen
            (\t ->
                case t of
                    "state" ->
                        D.map State (D.field "game" gameDecoder)

                    "board" ->
                        D.map BoardState (D.field "board" boardDecoder)

                    "typing" ->
                        D.map Typing (D.field "side" D.string)

                    "notice" ->
                        D.map Notice (D.field "message" D.string)

                    "unsent" ->
                        D.map Unsent (D.field "chat" (D.list D.string))

                    _ ->
                        D.map Problem (D.oneOf [ D.field "message" D.string, D.succeed "Something went wrong." ])
            )



-- RPC


rpc : String -> E.Value -> Decoder a -> (Result String a -> msg) -> Cmd msg
rpc method body decoder toMsg =
    Http.request
        { method = "POST"
        , headers = []
        , url = "/rpc/" ++ method
        , body = Http.jsonBody body
        , expect = expect toMsg decoder
        , timeout = Just 20000
        , tracker = Nothing
        }


expect : (Result String a -> msg) -> Decoder a -> Http.Expect msg
expect toMsg decoder =
    Http.expectStringResponse toMsg <|
        \response ->
            case response of
                Http.GoodStatus_ _ body ->
                    D.decodeString decoder body |> Result.mapError (\_ -> "The server sent something unexpected. Reload the page.")

                Http.BadStatus_ _ body ->
                    Err (D.decodeString (D.field "error" D.string) body |> Result.withDefault "Something went wrong. Try again.")

                Http.Timeout_ ->
                    Err timeoutText

                Http.NetworkError_ ->
                    Err offlineText

                Http.BadUrl_ _ ->
                    Err "Something went wrong."


offlineText : String
offlineText =
    "You're offline. Check your connection."


timeoutText : String
timeoutText =
    "That took too long. Check your connection."


{-| The request never reached the server.
-}
isOffline : String -> Bool
isOffline e =
    e == offlineText || e == timeoutText


errorText : String -> String
errorText =
    identity


playerField : Decoder Player
playerField =
    D.field "player" playerDecoder


me : (Result String Me -> msg) -> Cmd msg
me =
    rpc "me" (E.object []) (D.map3 Me playerField (D.field "games" (D.list summaryDecoder)) (D.field "total" D.int))


{-| Your games from `offset` on, and how many there are in all.
-}
moreGames : Int -> (Result String ( List Summary, Int ) -> msg) -> Cmd msg
moreGames offset =
    rpc "games"
        (E.object [ ( "offset", E.int offset ) ])
        (D.map2 Tuple.pair (D.field "games" (D.list summaryDecoder)) (D.field "total" D.int))


setName : String -> (Result String Player -> msg) -> Cmd msg
setName name =
    rpc "setName" (E.object [ ( "name", E.string name ) ]) playerField


prefsDecoder : Decoder Prefs
prefsDecoder =
    D.map4 Prefs
        (D.field "coach" D.bool)
        (D.field "coachHelp" D.bool)
        (D.field "moves" D.bool)
        (D.field "chat" D.bool)


prefsJson : Prefs -> E.Value
prefsJson p =
    E.object
        [ ( "coach", E.bool p.coach )
        , ( "coachHelp", E.bool p.coachHelp )
        , ( "moves", E.bool p.moves )
        , ( "chat", E.bool p.chat )
        ]


setPrefs : Prefs -> (Result String () -> msg) -> Cmd msg
setPrefs p =
    rpc "setPrefs" (prefsJson p) (D.succeed ())


{-| A new game. With a level, the computer takes the other seat.
-}
createGame : { clock : String, color : String, level : Maybe Int, coach : Bool } -> (Result String String -> msg) -> Cmd msg
createGame { clock, color, level, coach } =
    rpc "createGame"
        (E.object
            [ ( "clock", E.string clock )
            , ( "color", E.string color )
            , ( "level", level |> Maybe.map E.int |> Maybe.withDefault E.null )
            , ( "coach", E.bool coach )
            ]
        )
        (D.field "id" D.string)


credentials : String -> String -> E.Value
credentials name password =
    E.object [ ( "name", E.string name ), ( "password", E.string password ) ]


claim : String -> String -> (Result String Player -> msg) -> Cmd msg
claim name password =
    rpc "claim" (credentials name password) playerField


signIn : String -> String -> (Result String Player -> msg) -> Cmd msg
signIn name password =
    rpc "signIn" (credentials name password) playerField


signOut : (Result String Player -> msg) -> Cmd msg
signOut =
    rpc "signOut" (E.object []) playerField



-- THE FREE-FORM BOARD


{-| The id of your own board.
-}
myBoard : (Result String String -> msg) -> Cmd msg
myBoard =
    rpc "myBoard" (E.object []) (D.field "id" D.string)


{-| Ask a friend who's online over to your board, while you're at it.
-}
inviteToBoard : Int -> (Result String () -> msg) -> Cmd msg
inviteToBoard id =
    rpc "inviteToBoard" (E.object [ ( "id", E.int id ) ]) (D.succeed ())


declineBoard : String -> (Result String () -> msg) -> Cmd msg
declineBoard board =
    rpc "declineBoard" (E.object [ ( "id", E.string board ) ]) (D.succeed ())


setupsField : Decoder (List Setup)
setupsField =
    D.field "setups" (D.list (D.map3 Setup (D.field "id" D.int) (D.field "name" D.string) (D.field "board" D.string)))


setups : (Result String (List Setup) -> msg) -> Cmd msg
setups =
    rpc "setups" (E.object []) setupsField


{-| Saves a position, over the one with the same name if there is one.
-}
saveSetup : String -> String -> (Result String (List Setup) -> msg) -> Cmd msg
saveSetup name board =
    rpc "saveSetup" (E.object [ ( "name", E.string name ), ( "board", E.string board ) ]) setupsField


deleteSetup : Int -> (Result String (List Setup) -> msg) -> Cmd msg
deleteSetup id =
    rpc "deleteSetup" (E.object [ ( "id", E.int id ) ]) setupsField



-- LEADERBOARD


{-| Someone's games against other people, ever, and how many they won and drew.
-}
type alias Score =
    { id : Int
    , name : String
    , wins : Int
    , draws : Int
    , games : Int

    -- This season's; not sent with your own.
    , rank : Maybe Rank
    }


{-| All time: claimed names, best first, and your own score once you've
finished a game. `ladder` is this season's.
-}
type alias Leaderboard =
    { players : List Score
    , you : Maybe Score
    , ladder : Ladder
    }


{-| `from` is the points it starts at, `badge` its picture's name.
-}
type alias Rank =
    { name : String
    , badge : String
    , from : Int
    }


{-| Someone's season so far. `percent` is their share of games won.
-}
type alias Standing =
    { id : Int
    , name : String
    , points : Int
    , games : Int
    , percent : Int
    , rank : Rank
    , next : Maybe Rank
    }


type alias Champion =
    { season : Int
    , name : String
    , points : Int
    , rank : Rank
    }


type alias Ladder =
    { season : Int
    , ends : String
    , players : List Standing
    , you : Standing
    , ranks : List Rank
    , champions : List Champion
    }


{-| What you got for a game. `best` is Nothing while the engine is still
looking for best moves; `total` and `rank` are where the game took you.
-}
type alias GameScore =
    { result : String
    , base : Int
    , bonus : Int
    , best : Maybe Int
    , points : Int
    , total : Int
    , rank : Rank
    , up : Bool
    }


rankDecoder : Decoder Rank
rankDecoder =
    D.map3 Rank (D.field "name" D.string) (D.field "badge" D.string) (D.field "from" D.int)


gameScoreDecoder : Decoder GameScore
gameScoreDecoder =
    D.map8 GameScore
        (D.field "result" D.string)
        (D.field "base" D.int)
        (D.field "bonus" D.int)
        (D.field "best" (D.nullable D.int))
        (D.field "points" D.int)
        (D.field "total" D.int)
        (D.field "rank" rankDecoder)
        (D.field "up" D.bool)


{-| Someone's page: this season, all time, and the seasons before.
-}
type alias Profile =
    { season : Int
    , standing : Standing
    , allTime : Maybe Score
    , past : List PastSeason
    }


type alias PastSeason =
    { season : Int
    , points : Int
    , rank : Rank
    , champion : Bool
    }


player : Int -> (Result String Profile -> msg) -> Cmd msg
player id =
    rpc "player"
        (E.object [ ( "id", E.int id ) ])
        (D.map4 Profile
            (D.field "season" D.int)
            (D.field "standing" standingDecoder)
            (D.field "allTime" (D.nullable scoreDecoder))
            (D.field "past"
                (D.list
                    (D.map4 PastSeason
                        (D.field "season" D.int)
                        (D.field "points" D.int)
                        (D.field "rank" rankDecoder)
                        (D.field "champion" D.bool)
                    )
                )
            )
        )


scoreDecoder : Decoder Score
scoreDecoder =
    D.map6 Score
        (D.field "id" D.int)
        (D.field "name" D.string)
        (D.field "wins" D.int)
        (D.field "draws" D.int)
        (D.field "games" D.int)
        (D.maybe (D.field "rank" rankDecoder))


standingDecoder : Decoder Standing
standingDecoder =
    D.map7 Standing
        (D.field "id" D.int)
        (D.field "name" D.string)
        (D.field "points" D.int)
        (D.field "games" D.int)
        (D.field "percent" D.int)
        (D.field "rank" rankDecoder)
        (D.field "next" (D.nullable rankDecoder))


ladderDecoder : Decoder Ladder
ladderDecoder =
    D.map6 Ladder
        (D.field "season" D.int)
        (D.field "ends" D.string)
        (D.field "players" (D.list standingDecoder))
        (D.field "you" standingDecoder)
        (D.field "ranks" (D.list rankDecoder))
        (D.field "champions"
            (D.list
                (D.map4 Champion
                    (D.field "season" D.int)
                    (D.field "name" D.string)
                    (D.field "points" D.int)
                    (D.field "rank" rankDecoder)
                )
            )
        )


leaderboard : (Result String Leaderboard -> msg) -> Cmd msg
leaderboard =
    rpc "leaderboard"
        (E.object [])
        (D.map3 Leaderboard (D.field "players" (D.list scoreDecoder)) (D.field "you" (D.nullable scoreDecoder)) (D.field "ladder" ladderDecoder))



-- FRIENDS


done : Decoder ()
done =
    D.succeed ()


{-| The secret in your friend link.
-}
friendCode : (Result String String -> msg) -> Cmd msg
friendCode =
    rpc "friendCode" (E.object []) (D.field "code" D.string)


{-| Whose friend link it is, and how you stand with them ("you" if it's yours).
-}
friendLink : String -> (Result String ( String, String ) -> msg) -> Cmd msg
friendLink code =
    rpc "friendLink" (E.object [ ( "code", E.string code ) ]) (D.map2 Tuple.pair (D.field "name" D.string) (D.field "status" D.string))


addByLink : String -> (Result String () -> msg) -> Cmd msg
addByLink code =
    rpc "addByLink" (E.object [ ( "code", E.string code ) ]) done


{-| Ask the person you played in this game.
-}
addFriend : String -> (Result String () -> msg) -> Cmd msg
addFriend game =
    rpc "addFriend" (E.object [ ( "id", E.string game ) ]) done


acceptFriend : Int -> (Result String () -> msg) -> Cmd msg
acceptFriend id =
    rpc "acceptFriend" (E.object [ ( "id", E.int id ) ]) done


removeFriend : Int -> (Result String () -> msg) -> Cmd msg
removeFriend id =
    rpc "removeFriend" (E.object [ ( "id", E.int id ) ]) done


{-| Start a game with a friend. Returns the game to wait in.
-}
invite : { id : Int, clock : String, color : String } -> (Result String String -> msg) -> Cmd msg
invite { id, clock, color } =
    rpc "invite" (E.object [ ( "id", E.int id ), ( "clock", E.string clock ), ( "color", E.string color ) ]) (D.field "id" D.string)


answerInvite : String -> Bool -> (Result String String -> msg) -> Cmd msg
answerInvite game accept =
    rpc "answerInvite" (E.object [ ( "id", E.string game ), ( "accept", E.bool accept ) ]) (D.field "id" D.string)


{-| Claimed names matching what's typed: `( id, name )`.
-}
searchNames : String -> (Result String (List ( Int, String )) -> msg) -> Cmd msg
searchNames typed =
    rpc "searchNames"
        (E.object [ ( "name", E.string typed ) ])
        (D.field "people" (D.list (D.map2 Tuple.pair (D.field "id" D.int) (D.field "name" D.string))))


{-| Ask someone by their claimed name.
-}
askFriend : String -> (Result String () -> msg) -> Cmd msg
askFriend name =
    rpc "askFriend" (E.object [ ( "name", E.string name ) ]) done
