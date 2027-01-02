package io.github.yhzion.velody.tasks

import android.Manifest
import android.app.Application
import android.content.ContentProvider
import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Intent
import android.content.pm.ProviderInfo
import android.database.Cursor
import android.database.MatrixCursor
import android.database.sqlite.SQLiteDatabase
import android.net.Uri
import android.os.Bundle
import android.os.CancellationSignal
import android.provider.CalendarContract
import android.provider.CalendarContract.Calendars
import android.provider.CalendarContract.Events
import android.provider.CalendarContract.Reminders
import android.provider.ContactsContract
import android.provider.ContactsContract.Contacts
import android.provider.ContactsContract.Data
import android.provider.ContactsContract.RawContacts
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.Telephony
import androidx.test.core.app.ApplicationProvider
import io.github.yhzion.velody.tasks.PhoneArgs as A
import java.io.ByteArrayInputStream
import java.time.ZonedDateTime
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowContentResolver

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PhoneProviderBindingsTest {
    private lateinit var app: Application
    private lateinit var executor: PhoneCommsExecutors
    private lateinit var db: SQLiteDatabase
    private var writes = 0
    private var nullCursor: (Uri) -> Boolean = { false }
    private var beforeQuery: (Uri) -> Unit = {}
    private var ignoreDelete = false
    private var tombstone = false
    private var retainAggregate = false
    private var wrongInsertId = false
    private val start = ZonedDateTime.parse("2030-05-03T09:00:00+09:00[Asia/Seoul]")

    @Before fun setup() {
        app = ApplicationProvider.getApplicationContext()
        shadowOf(app).grantPermissions(Manifest.permission.READ_CONTACTS, Manifest.permission.WRITE_CONTACTS,
            Manifest.permission.READ_CALENDAR, Manifest.permission.WRITE_CALENDAR, Manifest.permission.READ_SMS)
        db = SQLiteDatabase.create(null)
        db.execSQL("CREATE TABLE contacts (_id INTEGER PRIMARY KEY, display_name TEXT)")
        db.execSQL("CREATE TABLE raw_contacts (_id INTEGER PRIMARY KEY, contact_id INTEGER, account_name TEXT, account_type TEXT, version INTEGER DEFAULT 4, deleted INTEGER DEFAULT 0, raw_contact_is_read_only INTEGER DEFAULT 0)")
        db.execSQL("CREATE TABLE data (_id INTEGER PRIMARY KEY, raw_contact_id INTEGER, contact_id INTEGER, data_version INTEGER DEFAULT 7, data1 TEXT, mimetype TEXT, is_read_only INTEGER DEFAULT 0)")
        db.execSQL("CREATE TABLE calendars (_id INTEGER PRIMARY KEY, account_name TEXT, account_type TEXT, calendar_access_level INTEGER, sync_events INTEGER, visible INTEGER, allowedReminders TEXT, maxReminders INTEGER)")
        db.execSQL("CREATE TABLE events (_id INTEGER PRIMARY KEY, calendar_id INTEGER, title TEXT, dtstart INTEGER, dtend INTEGER, eventTimezone TEXT, allDay INTEGER, deleted INTEGER DEFAULT 0)")
        db.execSQL("CREATE TABLE reminders (_id INTEGER PRIMARY KEY, event_id INTEGER, minutes INTEGER, method INTEGER)")
        db.execSQL("INSERT INTO calendars VALUES (3, 'local', 'LOCAL', 700, 1, 1, '0,1', 2)")
        register(ContactsContract.AUTHORITY, Rows())
        register(CalendarContract.AUTHORITY, Rows())
        executor = PhoneCommsExecutors(AndroidPhoneCommsBackend(app))
    }

    @After fun close() = db.close()

    private fun register(authority: String, provider: ContentProvider) {
        provider.attachInfo(app, ProviderInfo().apply { this.authority = authority })
        ShadowContentResolver.registerProviderInternal(authority, provider)
    }

    private fun command(id: String, args: A): PhoneCommand {
        val tool = requireNotNull(PhoneToolCatalog[id])
        return PhoneCommand(tool, args, "예시", if (tool.mode == PhoneTool.Mode.W) "연습" else null)
    }

    private suspend fun execute(id: String, args: A) = executor.execute(command(id, args))

    private fun verified(result: ToolResult) = assertEquals(ToolResult.Evidence.READBACK, (result as ToolResult.Verified).evidence)

    // Real selections run against independent Android column names, not rows keyed from the request.
    private open inner class Rows : ContentProvider() {
        override fun onCreate() = true
        override fun getType(uri: Uri): String? = null
        private fun table(uri: Uri) = when (uri) {
            RawContacts.CONTENT_URI -> "raw_contacts"
            Data.CONTENT_URI -> "data"
            Contacts.CONTENT_URI -> "contacts"
            Calendars.CONTENT_URI -> "calendars"
            Events.CONTENT_URI -> "events"
            Reminders.CONTENT_URI -> "reminders"
            else -> error("Unexpected collection: $uri")
        }

        override fun query(uri: Uri, projection: Array<out String>?, selection: String?,
            selectionArgs: Array<out String>?, sortOrder: String?): Cursor? {
            beforeQuery(uri)
            if (nullCursor(uri)) return null
            return db.query(table(uri), projection, selection, selectionArgs, null, null, sortOrder)
        }

        override fun insert(uri: Uri, values: ContentValues?): Uri {
            writes++
            val row = ContentValues(requireNotNull(values))
            if (uri == RawContacts.CONTENT_URI) row.put("contact_id", 30)
            if (uri == Data.CONTENT_URI) {
                row.put("contact_id", 30)
                db.execSQL("INSERT INTO contacts VALUES (30, ?)", arrayOf(row.getAsString("data1")))
            }
            val id = db.insertOrThrow(table(uri), null, row)
            return ContentUris.withAppendedId(uri, if (wrongInsertId && uri != RawContacts.CONTENT_URI) id + 1 else id)
        }

        override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?): Int {
            writes++
            val count = db.update(table(uri), values, selection, selectionArgs)
            if (uri == Data.CONTENT_URI && count == 1) {
                db.execSQL("UPDATE contacts SET display_name=(SELECT data1 FROM data WHERE _id=20) WHERE _id=30")
                db.execSQL("UPDATE data SET data_version=data_version+1 WHERE _id=20")
            }
            return count
        }

        override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int {
            writes++
            if (ignoreDelete) return 1
            if (uri == Events.CONTENT_URI && tombstone) {
                return db.update("events", ContentValues().apply { put("deleted", 1) }, selection, selectionArgs)
            }
            val count = db.delete(table(uri), selection, selectionArgs)
            if (uri == RawContacts.CONTENT_URI && count == 1) {
                db.execSQL("DELETE FROM data WHERE raw_contact_id NOT IN (SELECT _id FROM raw_contacts)")
                if (!retainAggregate) db.execSQL("DELETE FROM contacts WHERE _id NOT IN (SELECT contact_id FROM raw_contacts)")
            }
            return count
        }
    }

    @Test fun inboxBindsSubIdAndStopsEvenWhenProviderIgnoresLimit() = runTest {
        var subscription = 5
        var visited = 0
        val columns = arrayOf("_id", "address", "body", "date", "sub_id")
        register("sms", object : Rows() {
            override fun query(uri: Uri, projection: Array<out String>?, queryArgs: Bundle?, cancellationSignal: CancellationSignal?): Cursor {
                assertEquals(Telephony.Sms.Inbox.CONTENT_URI, uri)
                assertEquals(columns.toSet(), projection?.toSet())
                assertEquals(1, queryArgs?.getInt(ContentResolver.QUERY_ARG_LIMIT))
                assertEquals("date DESC, _id DESC", queryArgs?.getString(ContentResolver.QUERY_ARG_SQL_SORT_ORDER))
                return object : MatrixCursor(columns) {
                    override fun onMove(oldPosition: Int, newPosition: Int): Boolean {
                        assertEquals("Older SMS accessed", 0, newPosition)
                        visited++
                        return true
                    }
                }.apply {
                    addRow(arrayOf<Any?>(8L, "sender", "latest", 100L, subscription))
                    addRow(arrayOf<Any?>(7L, "sender", "older", 100L, subscription))
                }
            }
        })
        val request = command("smsInbox.read", A.LatestSms)
        val snapshot = requireNotNull(executor.prepare(request))
        assertEquals(5, snapshot.binding.subscriptionId)
        assertEquals(8L, snapshot.binding.fields["smsId"])
        assertEquals("latest", (executor.dispatch(snapshot) as ToolResult.Answer).text)
        assertTrue(visited > 0)
        val stale = requireNotNull(executor.prepare(request))
        subscription = 6
        assertSame(ToolResult.Ambiguous, executor.dispatch(stale))
    }

    private fun contact() {
        db.execSQL("INSERT INTO contacts VALUES (30, '예시')")
        db.execSQL("INSERT INTO raw_contacts (_id, contact_id) VALUES (10,30)")
        db.execSQL("INSERT INTO data (_id, raw_contact_id, contact_id, data1, mimetype) VALUES (20,10,30,'예시',?)",
            arrayOf(ContactsContract.CommonDataKinds.StructuredName.CONTENT_ITEM_TYPE))
    }

    @Test fun dataVersionGuardsTheActualWritableNameAndLastRawRemovesAggregate() = runTest {
        contact()
        assertEquals("예시", (execute("contact.read", A.Contact("예시")) as ToolResult.Answer).text)
        val rename = command("contact.edit", A.RenameContact("예시", "연습"))
        val stale = requireNotNull(executor.prepare(rename))
        assertEquals(7L, stale.binding.version)
        db.execSQL("UPDATE data SET data_version=8")
        assertFalse(executor.current(stale))
        assertSame(ToolResult.Ambiguous, executor.dispatch(stale))
        assertEquals(0, writes)
        verified(executor.execute(rename))
        verified(execute("contact.delete", A.Contact("연습")))
        assertEquals(2, writes)
    }

    @Test fun linkedRawMustKeepItsAggregateButAnOrphanCannotVerifyDeletion() = runTest {
        contact()
        retainAggregate = true
        assertTrue(execute("contact.delete", A.Contact("예시")) is ToolResult.Unverified)
        db.execSQL("DELETE FROM contacts")
        contact()
        db.execSQL("INSERT INTO raw_contacts (_id,contact_id) VALUES (11,30)")
        verified(execute("contact.delete", A.Contact("예시")))
        assertEquals(2, writes)
    }

    @Test fun actualBatchIdsAndLinkedDataVerifyCreation() = runTest {
        verified(execute("contact.create", A.Contact("예시")))
        assertEquals("예시", (execute("contact.read", A.Contact("예시")) as ToolResult.Answer).text)
        assertEquals(2, writes)
    }

    @Test fun creationChecksActualBatchIdsAndNullCursorsNeverAuthorizeAbsence() = runTest {
        nullCursor = { it == Data.CONTENT_URI }
        assertTrue(execute("contact.create", A.Contact("예시")) is ToolResult.Unavailable)
        assertEquals(0, writes)
        nullCursor = { false }
        wrongInsertId = true
        assertTrue(execute("contact.create", A.Contact("예시")) is ToolResult.Unverified)
        assertEquals(2, writes)
        nullCursor = { writes > 2 && it == RawContacts.CONTENT_URI }
        assertTrue(execute("contact.delete", A.Contact("예시")) is ToolResult.Unverified)
        assertEquals(3, writes)
    }

    @Test fun namesakeAppearingAfterReviewOrReadOnlyNameBlocksWrites() = runTest {
        contact()
        val request = command("contact.edit", A.RenameContact("예시", "연습"))
        val snapshot = requireNotNull(executor.prepare(request))
        db.execSQL("INSERT INTO contacts VALUES (31, '연습')")
        assertSame(ToolResult.Ambiguous, executor.dispatch(snapshot))
        db.execSQL("UPDATE contacts SET display_name='예시' WHERE _id=31")
        assertSame(ToolResult.Ambiguous, execute("contact.delete", A.Contact("예시")))
        db.execSQL("DELETE FROM contacts WHERE _id=31")
        db.execSQL("UPDATE data SET is_read_only=1")
        assertNull(executor.prepare(request))
        assertEquals(0, writes)
    }

    private fun createEvent() = command("event.create", A.CreateEvent("예시", start, start.plusHours(1)))

    @Test fun calendarAccessUsesIntegerContractAndRechecksEachEventAndReminderWrite() = runTest {
        db.execSQL("UPDATE calendars SET calendar_access_level='owner'")
        assertNull(executor.prepare(createEvent()))
        db.execSQL("UPDATE calendars SET calendar_access_level=500")
        verified(executor.execute(createEvent()))
        val edit = command("event.edit", A.RenameEvent("예시", "연습"))
        val delete = command("event.delete", A.Event("예시"))
        val alert = command("reminder.create", A.ReminderTime("예시", 15))
        db.execSQL("UPDATE calendars SET calendar_access_level=600")
        val snapshots = listOf(edit, delete, alert).map { requireNotNull(executor.prepare(it)) }
        db.execSQL("UPDATE calendars SET calendar_access_level=200")
        for (snapshot in snapshots) {
            assertFalse(executor.current(snapshot))
            assertTrue(executor.dispatch(snapshot) is ToolResult.Unavailable)
        }
        assertEquals(1, writes)
        assertEquals("예시", (execute("event.read", A.Event("예시")) as ToolResult.Answer).text)
        db.execSQL("UPDATE calendars SET calendar_access_level=700")
        verified(executor.execute(edit))
        verified(execute("event.delete", A.Event("연습")))
        assertEquals(3, writes)
    }

    @Test fun tombstoneIsNotALiveNamesakeAndCountingAnUnchangedRowCannotVerify() = runTest {
        verified(executor.execute(createEvent()))
        val delete = command("event.delete", A.Event("예시"))
        ignoreDelete = true
        assertTrue(executor.execute(delete) is ToolResult.Unverified)
        ignoreDelete = false
        tombstone = true
        verified(executor.execute(delete))
        assertNull(executor.prepare(delete))
        verified(executor.execute(createEvent()))
        assertEquals(4, writes)
    }

    @Test fun alertPolicyCapacityAndPostDeletePresenceAreObserved() = runTest {
        verified(executor.execute(createEvent()))
        val alert = command("reminder.create", A.ReminderTime("예시", 15))
        db.execSQL("UPDATE calendars SET allowedReminders='0,11'")
        assertNull(executor.prepare(alert))
        db.execSQL("UPDATE calendars SET allowedReminders='1', maxReminders=0")
        assertNull(executor.prepare(alert))
        db.execSQL("UPDATE calendars SET maxReminders=1")
        verified(executor.execute(alert))
        val edit = requireNotNull(executor.prepare(command("reminder.edit", A.ReminderTime("예시", 20))))
        val delete = requireNotNull(executor.prepare(command("reminder.delete", A.Reminder("예시"))))
        db.execSQL("UPDATE calendars SET calendar_access_level=200")
        assertTrue(executor.dispatch(edit) is ToolResult.Unavailable)
        assertTrue(executor.dispatch(delete) is ToolResult.Unavailable)
        assertEquals(2, writes)
        db.execSQL("UPDATE calendars SET calendar_access_level=700")
        verified(execute("reminder.edit", A.ReminderTime("예시", 20)))
        assertEquals("20 minutes", (execute("reminder.read", A.Reminder("예시")) as ToolResult.Answer).text)
        ignoreDelete = true
        assertTrue(execute("reminder.delete", A.Reminder("예시")) is ToolResult.Unverified)
        ignoreDelete = false
        verified(execute("reminder.delete", A.Reminder("예시")))
        assertEquals(5, writes)
    }

    @Test fun cancellationDuringLastCalendarCheckPreventsMutation() = runTest {
        val snapshot = requireNotNull(executor.prepare(createEvent()))
        val work: Deferred<ToolResult> = async(start = CoroutineStart.LAZY) { executor.dispatch(snapshot) }
        var reads = 0
        beforeQuery = { if (it == Events.CONTENT_URI && ++reads == 2) work.cancel() }
        work.start()
        work.join()
        assertEquals(2, reads)
        assertTrue(work.isCancelled)
        assertEquals(0, writes)
    }

    private val tree = DocumentsContract.buildTreeDocumentUri("test.documents", "folder:root")
    private val parent = DocumentsContract.buildDocumentUriUsingTree(tree, "folder:root")
    private val child = DocumentsContract.buildDocumentUriUsingTree(tree, "folder:item")
    private var childName: String? = null
    private var childSize: Long? = null
    private var flags = Document.FLAG_SUPPORTS_RENAME or Document.FLAG_SUPPORTS_DELETE
    private var parentFlags = Document.FLAG_DIR_SUPPORTS_CREATE

    private fun registerTree() {
        app.contentResolver.takePersistableUriPermission(tree, Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
        register("test.documents", object : Rows() {
            override fun query(uri: Uri, projection: Array<out String>?, selection: String?, selectionArgs: Array<out String>?, sortOrder: String?): Cursor? {
                if (nullCursor(uri)) return null
                if (uri == parent) return MatrixCursor(arrayOf("document_id", "mime_type", "flags")).apply {
                    addRow(arrayOf<Any>("folder:root", Document.MIME_TYPE_DIR, parentFlags))
                }
                assertEquals(DocumentsContract.buildChildDocumentsUriUsingTree(tree, "folder:root"), uri)
                return MatrixCursor(arrayOf("document_id", "_display_name", "mime_type", "flags", "last_modified", "_size")).apply {
                    if (childName != null) addRow(arrayOf<Any?>("folder:item", childName, "text/plain", flags, 1L, childSize))
                }
            }

            override fun call(method: String, arg: String?, extras: Bundle?): Bundle {
                val uri = requireNotNull(extras).getParcelable("uri", Uri::class.java)
                writes++
                when (method) {
                    "android:createDocument" -> {
                        assertEquals(parent, uri)
                        assertEquals("text/plain", extras.getString("mime_type"))
                        childName = extras.getString("_display_name")
                    }
                    "android:renameDocument" -> {
                        assertEquals(child, uri)
                        childName = extras.getString("_display_name")
                    }
                    "android:deleteDocument" -> {
                        assertEquals(child, uri)
                        childName = null
                    }
                    else -> error("Unexpected operation: $method")
                }
                return Bundle().apply { putParcelable("uri", child) }
            }
        })
    }

    @Test fun treeCreationUsesParentDocumentAndDeletionNeedsSuccessfulListing() = runTest {
        registerTree()
        val create = command("document.create", A.CreateDocument("예시"))
        parentFlags = 0
        assertNull(executor.prepare(create))
        parentFlags = Document.FLAG_DIR_SUPPORTS_CREATE
        shadowOf(app.contentResolver).registerInputStreamSupplier(child) { ByteArrayInputStream(byteArrayOf()) }
        verified(executor.execute(create))
        assertSame(ToolResult.Ambiguous, executor.execute(create))
        verified(execute("document.edit", A.RenameDocument("예시", "연습")))
        nullCursor = { writes == 3 }
        assertTrue(execute("document.delete", A.Document("연습")) is ToolResult.Unverified)
        assertEquals(3, writes)
    }

    @Test fun failedOrOversizePreReadNeverRenamesOrAllocatesFromAvailable() = runTest {
        registerTree()
        childName = "예시"
        val rename = command("document.edit", A.RenameDocument("예시", "연습"))
        flags = Document.FLAG_SUPPORTS_WRITE
        assertNull(executor.prepare(rename))
        flags = Document.FLAG_SUPPORTS_RENAME
        var opened = 0
        var read = 0
        var closed = false
        shadowOf(app.contentResolver).registerInputStreamSupplier(child) {
            opened++
            object : ByteArrayInputStream(ByteArray(70_000)) {
                override fun available(): Int = error("Untrusted allocation hint")
                override fun read(): Int = super.read().also { if (it >= 0) read++ }
                override fun read(b: ByteArray, off: Int, len: Int): Int = super.read(b, off, len).also { if (it > 0) read += it }
                override fun close() { closed = true }
            }
        }
        childSize = Long.MAX_VALUE
        assertTrue(executor.execute(rename) is ToolResult.Unavailable)
        assertEquals(0, opened)
        childSize = null
        assertTrue(executor.execute(rename) is ToolResult.Unavailable)
        assertEquals(65_537, read)
        assertTrue(closed)
        assertEquals(0, writes)
    }
}
